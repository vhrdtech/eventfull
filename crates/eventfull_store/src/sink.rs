//! Where a run's pieces go: piece files, a chain folder's by ww_tape_fs's [Files] store.

use std::path::Path;

use ww_tape::{BlockId, ChunkHead, ColumnSpec, Definitions, Placed, TapeWriter};
use ww_tape_fs::{FileSink, Files};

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
    pub fn at(self, dir: &Path) -> Files {
        Files::new(dir)
    }
}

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
    /// A chunk block ([TapeWriter::write_chunk]); where it starts in the piece, after the puts placed before it, and
    /// its unit hash as the writer states it.
    pub fn write_chunk(&mut self, head: &ChunkHead, columns: &[(ColumnSpec, &[u8])]) -> Result<Placed, StoreError> {
        Ok(self.w.write_chunk(self.defs, head, columns)?)
    }

    /// A small block placed in the next gap ([TapeWriter::defer_block]).
    pub fn defer_block(&mut self, block: Vec<u8>) -> Result<(), StoreError> {
        Ok(self.w.defer_block(self.defs, block)?)
    }

    /// A record block of data ([TapeWriter::write_block]).
    pub fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError> {
        self.w.write_block(self.defs, block)?;
        Ok(())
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
}
