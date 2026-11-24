//! Where a run's pieces go: piece files, a chain folder's by ww_tape_fs's [Files] store, or pieces in memory, a
//! chain's by ww_tape's [MemPieces] ([RunTapes]).

use std::path::Path;

use ww_tape::piece::CUT_SLACK;
use ww_tape::sink::{MemError, MemPiece, MemPieces, MemSink, PieceStore, TapeSink};
use ww_tape::{BlockId, ByteSource, ChunkHead, ColumnSpec, Definitions, Placed, TapeWriter, TrackNum};
use ww_tape_fs::{FilePieces, FileSink, FileSource, FsError};

use crate::error::{StoreError, io};

/// The factory of a store's pieces: the tape store of each chain folder.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Sinks;

impl Sinks {
    /// The store of the pieces of the chain folder `dir`, a file per piece.
    #[expect(
        clippy::unused_self,
        reason = "writers and recovery take the sink factory as a value; this one has no fields"
    )]
    pub fn at(self, dir: &Path) -> RunTapes {
        RunTapes::Files(FilePieces::new(dir))
    }
}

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

/// The tapes of a run's chain: a file per piece in the chain's folder, or a memory tape per piece.
#[derive(Debug, Clone)]
pub(crate) enum RunTapes {
    Files(FilePieces),
    Memory(MemPieces),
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
            Self::Files(t) => Some(t.path_of(key)),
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
            Self::Files(t) => t.create(key).map(RunSink::File).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::create(t, key).map(RunSink::Memory).map_err(SinkError::Memory),
        }
    }

    fn reopen(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => t.reopen(key).map(|s| s.map(RunSink::File)).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::reopen(t, key).map(|s| s.map(RunSink::Memory)).map_err(SinkError::Memory),
        }
    }

    fn closed(&self, key: &u64) -> Result<Option<RunSource>, SinkError> {
        match self {
            Self::Files(t) => t.closed(key).map(|s| s.map(RunSource::File)).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::closed(t, key).map(|s| s.map(RunSource::Memory)).map_err(SinkError::Memory),
        }
    }

    fn create_whole(&mut self, key: &u64) -> Result<RunSink, SinkError> {
        match self {
            Self::Files(t) => t.create_whole(key).map(RunSink::File).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::create_whole(t, key).map(RunSink::Memory).map_err(SinkError::Memory),
        }
    }

    fn open_whole(&mut self, key: &u64) -> Result<Option<RunSink>, SinkError> {
        match self {
            Self::Files(t) => t.open_whole(key).map(|s| s.map(RunSink::File)).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::open_whole(t, key).map(|s| s.map(RunSink::Memory)).map_err(SinkError::Memory),
        }
    }

    fn first_from(&self, from: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => t.first_from(from).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::first_from(t, from).map_err(SinkError::Memory),
        }
    }

    fn remove(&mut self, key: &u64) -> Result<bool, SinkError> {
        match self {
            Self::Files(t) => t.remove(key).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::remove(t, key).map_err(SinkError::Memory),
        }
    }

    fn drop_front(&mut self, key: &u64, to: u64) -> Result<Option<u64>, SinkError> {
        match self {
            Self::Files(t) => t.drop_front(key, to).map_err(SinkError::File),
            Self::Memory(t) => PieceStore::drop_front(t, key, to).map_err(SinkError::Memory),
        }
    }
}

/// A piece writer on a sink of [RunTapes].
pub(crate) type Writer = TapeWriter<RunSink>;

/// Make the folder `path` of a run or a chain; refused when it is there.
pub(crate) fn create_dir(path: &Path) -> Result<(), StoreError> {
    std::fs::create_dir(path).map_err(io("creating a folder", path))
}

/// The piece being written with the definitions its chain holds: what every write of data passes to ww_tape, which
/// puts the definitions the data needs before it.
pub(crate) struct Out<'a> {
    pub w: &'a mut Writer,
    pub defs: &'a Definitions,
    /// The first tick of each track with a chunk in the piece, by track id: kept for a chain in memory
    pub firsts: Option<&'a mut std::collections::BTreeMap<u64, i64>>,
    /// The tracks a block of the chain names ([Chain::declare](crate::chain::Chain::declare))
    pub named: &'a mut std::collections::BTreeSet<u32>,
}

impl Out<'_> {
    /// A chunk block ([TapeWriter::write_chunk]); where it starts in the piece, after the puts placed before it, and
    /// its unit hash as the writer states it.
    pub fn write_chunk(&mut self, head: &ChunkHead, columns: &[(ColumnSpec, &[u8])]) -> Result<Placed, StoreError> {
        let placed = self.w.write_chunk(self.defs, head, columns)?;
        self.named.insert(head.track_number.get());
        if let Some(firsts) = self.firsts.as_deref_mut() {
            let first = firsts.entry(head.track_id.get()).or_insert(head.first_tick);
            *first = (*first).min(head.first_tick);
        }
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

    /// Put a state track's item at `ticks` ([TapeWriter::put]).
    pub fn put(&mut self, track: u32, ticks: i64, item: &[u8]) -> Result<(), StoreError> {
        self.w.put(self.defs, TrackNum::new(track), ticks, item)?;
        self.named.insert(track);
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
