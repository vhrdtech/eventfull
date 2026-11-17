//! Where a run's pieces go: piece files, by ww_tape's [Files] factory.

use std::path::Path;

use ww_tape::{BlockId, ChunkHead, ColumnSpec, Definitions, FileSink, Files, TapeWriter};

use crate::error::{StoreError, io};

/// The factory of a store's pieces.
pub(crate) type Sinks = Files;

/// A piece writer on a sink of [Sinks].
pub(crate) type Writer = TapeWriter<FileSink>;

/// Make the folder `path` of a run or a chain; refused when it is there.
pub(crate) fn create_dir(path: &Path) -> Result<(), StoreError> {
    std::fs::create_dir(path).map_err(io("creating a folder", path))
}

/// The piece being written with the definitions its chain holds: what every write of data passes to ww_tape, which
/// puts the definitions the data needs before it.
pub(crate) struct Out<'a> {
    pub w: &'a mut Writer,
    pub defs: &'a Definitions,
}

impl Out<'_> {
    /// A chunk block ([TapeWriter::write_chunk]); where it starts in the piece.
    pub fn write_chunk(&mut self, head: &ChunkHead, columns: &[(ColumnSpec, &[u8])]) -> Result<u64, StoreError> {
        // TODO(CORE-74): the offset ww_tape places the chunk at, after the puts before it
        let offset = self.w.bytes();
        self.w.write_chunk(self.defs, head, columns)?;
        Ok(offset)
    }

    /// A small block placed in the next gap ([TapeWriter::defer_block]).
    pub fn defer_block(&mut self, block: Vec<u8>) -> Result<(), StoreError> {
        Ok(self.w.defer_block(self.defs, block)?)
    }

    /// A record block of data ([TapeWriter::write_block]).
    pub fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError> {
        Ok(self.w.write_block(self.defs, block)?)
    }

    /// Put a state track's item at `ticks` ([TapeWriter::put]).
    pub fn put(&mut self, track: u32, ticks: i64, item: &[u8]) -> Result<(), StoreError> {
        self.w.put(self.defs, track, ticks, item)?;
        Ok(())
    }

    /// Session and seq of the next block the writer places ([TapeWriter::next_id]).
    pub fn next_id(&self) -> BlockId {
        self.w.next_id()
    }

    /// Bytes of the piece so far.
    pub fn bytes(&self) -> u64 {
        self.w.bytes()
    }
}
