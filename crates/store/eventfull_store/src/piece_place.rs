//! The piece a memory project's writer writes now, and where it lies: in memory, or in the file the project spilled to.
//!
//! The writer writes through a [PieceSink], which finds the piece's place anew at each write. So a spill moves a piece while it
//! is written: it copies the bytes, then changes the place between two writes ([PiecePlace::held]). The writer never writes to a
//! file that may yet be refused for want of room (CORE-271).

use std::sync::{Arc, MutexGuard};

use ww_tape::sink::{MemSink, TapeSink};

use crate::marks::Marks;
use crate::sink::SinkError;
use crate::spill_file::SpillSink;
use crate::sync::Mutex;

/// Where a piece being written lies.
#[derive(Debug)]
pub(crate) enum Place {
    /// In memory.
    Memory(MemSink),
    /// In the file spilled to.
    Spilled(SpillSink),
}

/// The piece being written.
#[derive(Debug, Default)]
pub(crate) struct Written {
    /// Its seq and place; None before the first and once its writer is gone
    pub(crate) piece: Option<(u64, Place)>,
    /// How often a piece was cut shorter: bytes copied before may be others now
    pub(crate) truncates: u64,
}

/// The piece a memory project's writer writes now, shared by the writer and a spill.
#[derive(Debug, Clone)]
pub(crate) struct PiecePlace(Arc<Mutex<Written>>);

impl PiecePlace {
    /// No piece is written yet.
    pub(crate) fn new(marks: Marks) -> Self {
        Self(Arc::new(Mutex::new(marks.lock("memory.written"), Written::default())))
    }

    /// The piece written now. While the guard is held nothing is written to it, and no other is begun.
    pub(crate) fn held(&self) -> MutexGuard<'_, Written> {
        self.0.held("a move of the piece written that panicked leaves it in no state to trust")
    }

    /// The sink of piece `seq`, which `make` places: the piece written from now on.
    pub(crate) fn begin(&self, seq: u64, make: impl FnOnce() -> Result<Option<Place>, SinkError>) -> Result<Option<PieceSink>, SinkError> {
        let mut written = self.held();
        let Some(place) = make()? else { return Ok(None) };
        written.piece = Some((seq, place));
        Ok(Some(PieceSink { at: self.clone(), seq }))
    }
}

/// The sink of piece `seq`, wherever it lies now ([PiecePlace]).
#[derive(Debug)]
pub(crate) struct PieceSink {
    at: PiecePlace,
    seq: u64,
}

impl PieceSink {
    /// `f` done on the piece's place; refused once another piece is written.
    fn with<R>(&self, f: impl FnOnce(&mut Place) -> Result<R, SinkError>) -> Result<R, SinkError> {
        f(self.place_in(&mut self.at.held())?)
    }

    /// The piece's place in `written`.
    fn place_in<'a>(&self, written: &'a mut Written) -> Result<&'a mut Place, SinkError> {
        match written.piece.as_mut() {
            Some((seq, place)) if *seq == self.seq => Ok(place),
            _ => Err(SinkError::Refused("writing a piece after the next one began")),
        }
    }
}

impl Drop for PieceSink {
    /// The piece is free for the next writer.
    fn drop(&mut self) {
        // a poisoned place is trusted by nobody: each later use of it panics
        if let Some(mut written) = self.at.0.held_unless_poisoned()
            && written.piece.as_ref().is_some_and(|(seq, _)| *seq == self.seq)
        {
            written.piece = None;
        }
    }
}

impl TapeSink for PieceSink {
    type Error = SinkError;

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), SinkError> {
        self.with(|p| match p {
            Place::Memory(s) => s.write_all(bytes).map_err(SinkError::Memory),
            Place::Spilled(s) => s.write_all(bytes),
        })
    }

    fn sync(&mut self) -> Result<(), SinkError> {
        self.with(|p| match p {
            Place::Memory(s) => s.sync().map_err(SinkError::Memory),
            Place::Spilled(s) => s.sync(),
        })
    }

    fn close(&mut self) -> Result<(), SinkError> {
        self.with(|p| match p {
            Place::Memory(s) => s.close().map_err(SinkError::Memory),
            Place::Spilled(s) => s.close(),
        })
    }

    fn size(&self) -> Result<u64, SinkError> {
        self.with(|p| match p {
            Place::Memory(s) => TapeSink::size(s).map_err(SinkError::Memory),
            Place::Spilled(s) => TapeSink::size(s),
        })
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SinkError> {
        self.with(|p| match p {
            Place::Memory(s) => TapeSink::read_at(s, offset, buf).map_err(SinkError::Memory),
            Place::Spilled(s) => TapeSink::read_at(s, offset, buf),
        })
    }

    fn truncate(&mut self, len: u64) -> Result<(), SinkError> {
        let mut written = self.at.held();
        // counted whether or not it fails: one that failed may have cut
        written.truncates += 1;
        match self.place_in(&mut written)? {
            Place::Memory(s) => s.truncate(len).map_err(SinkError::Memory),
            Place::Spilled(s) => s.truncate(len),
        }
    }

    /// The bytes a piece in memory holds up front; nothing in a file.
    fn reserve(&mut self, bytes: u64) {
        let reserved = self.with(|p| {
            if let Place::Memory(s) = p {
                s.reserve(bytes);
            }
            Ok(())
        });
        debug_assert!(reserved.is_ok(), "a piece is reserved when it begins: {reserved:?}");
    }

    /// A piece of its own starts at 0, in memory and in a file.
    fn rebase(&mut self, base: u64) -> Result<(), SinkError> {
        self.with(|p| match p {
            Place::Memory(s) => s.rebase(base).map_err(SinkError::Memory),
            Place::Spilled(s) => s.rebase(base),
        })
    }
}
