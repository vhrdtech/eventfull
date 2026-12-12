//! Where a project's pieces go ([RunTapes]): its file or a stream file, by ww_tape_fs's [FilePieces], or a memory
//! project's tape, by ww_tape's [MemPieces].

use ww_tape::piece::CUT_SLACK;
use ww_tape::sink::{MemError, MemPiece, MemPieces, MemSink, PieceStore, TapeSink};
use ww_tape::{BlockId, ByteSource, ChunkHead, ColumnSpec, Definitions, Placed, TapeWriter};
use ww_tape_fs::{FilePieces, FileSink, FileSource, FsError};

use crate::error::StoreError;

/// Why a piece's sink failed: its file's, or its memory tape's.
#[derive(Debug)]
pub enum SinkError {
    /// A piece file's.
    File(FsError),
    /// A memory tape's.
    Memory(MemError),
}

impl core::fmt::Display for SinkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(e) => write!(f, "{e}"),
            Self::Memory(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SinkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::File(e) => Some(e),
            Self::Memory(e) => Some(e),
        }
    }
}

/// The tapes of a run's chain: its file, a file per piece in the project's folder, or a memory tape per piece.
#[derive(Debug, Clone)]
pub(crate) enum RunTapes {
    Files(FileTapes),
    Memory(MemPieces),
}

/// Piece files: every piece in one file, or a file per piece in a folder, named after its seq and the label in force.
#[derive(Debug, Clone)]
pub(crate) struct FileTapes {
    files: FilePieces,
    /// The label each piece file created from now on takes after its seq, until another is set
    label: Option<String>,
}

impl RunTapes {
    /// Every piece in the one file at `path`.
    pub(crate) fn file(path: &std::path::Path) -> Self {
        Self::Files(FileTapes { files: FilePieces::file(path), label: None })
    }

    /// A file per piece in the folder `dir`, each named after its seq and `label` until another is set
    /// ([Self::set_label]).
    pub(crate) fn folder(dir: &std::path::Path, label: Option<String>) -> Self {
        Self::Files(FileTapes { files: FilePieces::new(dir), label })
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
    File(FileSink),
    Memory(MemSink),
}

impl core::fmt::Debug for RunSink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(_) => f.write_str("RunSink::File"),
            Self::Memory(s) => f.debug_tuple("RunSink::Memory").field(s).finish(),
        }
    }
}

/// A finished piece read back.
#[derive(Debug)]
pub(crate) enum RunSource {
    File(FileSource),
    Memory(MemPiece),
}

impl TapeSink for RunSink {
    type Error = SinkError;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.write_all(bytes).map_err(SinkError::File),
            Self::Memory(s) => s.write_all(bytes).map_err(SinkError::Memory),
        }
    }

    fn sync(&mut self) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.sync().map_err(SinkError::File),
            Self::Memory(s) => s.sync().map_err(SinkError::Memory),
        }
    }

    fn close(&mut self) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.close().map_err(SinkError::File),
            Self::Memory(s) => s.close().map_err(SinkError::Memory),
        }
    }

    fn size(&self) -> Result<u64, SinkError> {
        match self {
            Self::File(s) => TapeSink::size(s).map_err(SinkError::File),
            Self::Memory(s) => TapeSink::size(s).map_err(SinkError::Memory),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::File),
            Self::Memory(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::Memory),
        }
    }

    fn truncate(&mut self, len: u64) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.truncate(len).map_err(SinkError::File),
            Self::Memory(s) => s.truncate(len).map_err(SinkError::Memory),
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
        }
    }

    fn base(&self) -> u64 {
        match self {
            Self::File(s) => s.base(),
            Self::Memory(s) => s.base(),
        }
    }

    fn holds_pieces(&self) -> bool {
        match self {
            Self::File(s) => s.holds_pieces(),
            Self::Memory(s) => s.holds_pieces(),
        }
    }

    fn rebase(&mut self, base: u64) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.rebase(base).map_err(SinkError::File),
            Self::Memory(s) => s.rebase(base).map_err(SinkError::Memory),
        }
    }
}

impl ByteSource for RunSource {
    type Error = SinkError;

    fn size(&self) -> Result<u64, SinkError> {
        match self {
            Self::File(s) => s.size().map_err(SinkError::File),
            Self::Memory(s) => s.size().map_err(SinkError::Memory),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        match self {
            Self::File(s) => s.read_at(offset, buf).map_err(SinkError::File),
            Self::Memory(s) => s.read_at(offset, buf).map_err(SinkError::Memory),
        }
    }
}

impl RunTapes {
    /// The file of piece `key`; None for a piece in memory.
    pub(crate) fn path_of(&self, key: u64) -> Option<std::path::PathBuf> {
        match self {
            Self::Files(t) => Some(t.files.path_of(key)),
            Self::Memory(_) => None,
        }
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

    fn create(&mut self, key: &u64) -> Result<RunSink, SinkError> {
        match self {
            Self::Files(t) => {
                t.files.set_next_label(t.label.as_deref()).map_err(SinkError::File)?;
                t.files.create(key).map(RunSink::File).map_err(SinkError::File)
            }
            Self::Memory(t) => PieceStore::create(t, key).map(RunSink::Memory).map_err(SinkError::Memory),
        }
    }

    fn reopen(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => t.files.reopen(key).map(|s| s.map(RunSink::File)).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::reopen(t, key).map(|s| s.map(RunSink::Memory)).map_err(SinkError::Memory),
        }
    }

    fn closed(&self, key: &u64) -> Result<Option<RunSource>, SinkError> {
        match self {
            Self::Files(t) => t.files.closed(key).map(|s| s.map(RunSource::File)).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::closed(t, key).map(|s| s.map(RunSource::Memory)).map_err(SinkError::Memory),
        }
    }

    fn create_whole(&mut self, key: &u64) -> Result<RunSink, SinkError> {
        match self {
            Self::Files(t) => t.files.create_whole(key).map(RunSink::File).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::create_whole(t, key).map(RunSink::Memory).map_err(SinkError::Memory),
        }
    }

    fn open_whole(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => t.files.open_whole(key).map(|s| s.map(RunSink::File)).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::open_whole(t, key).map(|s| s.map(RunSink::Memory)).map_err(SinkError::Memory),
        }
    }

    fn first_from(&self, from: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => t.files.first_from(from).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::first_from(t, from).map_err(SinkError::Memory),
        }
    }

    fn remove(&mut self, key: &u64) -> Result<bool, SinkError> {
        match self {
            Self::Files(t) => t.files.remove(key).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::remove(t, key).map_err(SinkError::Memory),
        }
    }

    fn drop_front(&mut self, key: &u64, to: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => t.files.drop_front(key, to).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::drop_front(t, key, to).map_err(SinkError::Memory),
        }
    }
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
