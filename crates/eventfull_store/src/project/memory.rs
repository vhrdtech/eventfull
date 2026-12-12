//! A project kept in memory ([ProjectFile::memory](crate::ProjectFile::memory)): its pieces are memory tapes, one per
//! piece, cut by bytes, the oldest dropped once they hold more than the project's [MemoryBound].

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Weak};

use eventfull_core::RunId;
use ww_tape::ByteSource;
use ww_tape::sink::{MemError, MemPieces};

use crate::error::StoreError;
use crate::live::LiveRun;
use crate::sink::SinkError;

/// The bound of a memory project ([ProjectFile::memory](crate::ProjectFile::memory)).
///
/// It bounds the bytes of the project's pieces: past it at a cut, the oldest pieces are dropped, and held bytes stay at
/// most the bound plus the piece being written. A piece is cut at [ProjectOptions::cut](crate::ProjectOptions::cut) bytes,
/// an eighth of the bound or [MEMORY_PIECE_BYTES_MAX], whichever is least, counted past the definitions it carries at
/// its head; the bound counts whole pieces, those definitions too. What the writer and each reader in the
/// process keep per chunk, block, record or piece (verdict cells, group sums, chunk lists, directories, caches) goes
/// when its piece is dropped, so the process's memory stops growing once the bound is first reached, but for the
/// entry ww_tape keeps for each piece ever cut (CORE-99). The bound does not cover what stays per track or per
/// definition, the caches' own bounds ([ChunkCache](crate::ChunkCache),
/// [SERIES_BLOCKS_KEPT](crate::SERIES_BLOCKS_KEPT)) filled with pieces held, the open chunks, live snapshots a
/// caller keeps (each holds what it names), nor the pieces a reader not refreshed since a drop still holds: a
/// [MemoryChain](crate::MemoryChain) lets go of them at its next rescan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBound {
    /// Bytes the project's pieces may hold, at least [MEMORY_BYTES_MIN].
    pub bytes_max: u64,
}

impl MemoryBound {
    /// Bytes a piece is cut at: an eighth of the bound or [MEMORY_PIECE_BYTES_MAX], whichever is least.
    pub(crate) fn piece_bytes_max(self) -> u64 {
        (self.bytes_max / 8).min(MEMORY_PIECE_BYTES_MAX)
    }

    /// Bytes a summary block holds at most: a sixteenth of a piece, so the blocks a cut writes stay within a piece's
    /// cut.
    pub(crate) fn summary_block_bytes_max(self) -> u32 {
        u32::try_from(self.piece_bytes_max() / 16).unwrap_or(u32::MAX)
    }
}

/// Default of [MemoryBound::bytes_max]: 32 MiB.
pub const MEMORY_BYTES_DEFAULT: u64 = 32 << 20;

/// Least [MemoryBound::bytes_max]: 1 MiB, pieces cut at 128 KiB past the definitions each carries, eventfull_core's
/// bundle the largest of them.
pub const MEMORY_BYTES_MIN: u64 = 1 << 20;

/// Most bytes a piece of a memory project is cut at: 1 MiB, so a drop lets go of a bounded part of the project
/// whatever its bound.
pub const MEMORY_PIECE_BYTES_MAX: u64 = 1 << 20;

/// Most bytes of sample values in a chunk of a memory-only track ([crate::SeriesChain::Memory]): 64 KiB.
///
/// Whatever the run's chunk bytes, the bound counts all but that of a track written and drops in steps of it.
pub const MEMORY_CHUNK_BYTES_MAX: u64 = 64 << 10;

impl Default for MemoryBound {
    fn default() -> Self {
        Self { bytes_max: MEMORY_BYTES_DEFAULT }
    }
}

/// What a memory project holds now and what its bound dropped ([RunWriter::memory_held](crate::RunWriter::memory_held)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryHeld {
    /// Bytes of the pieces held, the one being written too.
    pub bytes: u64,
    /// Pieces held.
    pub pieces: u64,
    /// The seq of the oldest piece held: pieces before it were dropped.
    pub first_piece: u64,
    /// Pieces dropped, oldest first, since the project started.
    pub dropped_pieces: u64,
    /// Bytes of the pieces dropped.
    pub dropped_bytes: u64,
}

/// The first tick of each run's track with a chunk in a piece, by run and track id.
type Firsts = BTreeMap<(RunId, u64), i64>;

/// The pieces of a memory project, its oldest dropped while they hold more than the bound.
pub(crate) struct Ring {
    pub(crate) tapes: MemPieces,
    bytes_max: u64,
    dropped_pieces: u64,
    dropped_bytes: u64,
    /// For each piece a chunk was placed in, oldest first: its seq and the first tick of each run's track with a
    /// chunk in it, by run and track id
    firsts: VecDeque<(u64, Firsts)>,
    /// What readers in the process see of each run: its tracks drop the chunks of the pieces dropped
    lives: Vec<Weak<LiveRun>>,
    /// The newest piece seen: a newer one means a cut
    newest: Option<u64>,
}

pub(crate) fn mem_err(what: &'static str) -> impl FnOnce(MemError) -> StoreError {
    move |e| StoreError::Write(ww_tape::WriteError::Sink { what, error: SinkError::Memory(e) })
}

impl Ring {
    /// The pieces in `tapes`, bounded by `bound`.
    pub(crate) fn new(tapes: MemPieces, bound: MemoryBound) -> Self {
        Self {
            tapes,
            bytes_max: bound.bytes_max,
            dropped_pieces: 0,
            dropped_bytes: 0,
            firsts: VecDeque::new(),
            lives: Vec::new(),
            newest: None,
        }
    }

    /// Readers of run `live` see its chunks of dropped pieces go.
    pub(crate) fn add_run(&mut self, live: &Arc<LiveRun>) {
        self.lives.retain(|l| l.strong_count() > 0);
        self.lives.push(Arc::downgrade(live));
    }

    /// A chunk of track `track` of run `run`, first tick `first_tick`, was placed in piece `seq`: a piece newer than
    /// any before means a cut, after which the oldest pieces past the bound are dropped.
    pub(crate) fn placed(&mut self, seq: u64, (run, track): (RunId, u64), first_tick: i64) -> Result<(), StoreError> {
        let cut = self.firsts.back().is_none_or(|(last, _)| *last < seq);
        if cut {
            self.firsts.push_back((seq, BTreeMap::new()));
        }
        if let Some((_, f)) = self.firsts.iter_mut().rev().find(|(s, _)| *s == seq) {
            let first = f.entry((run, track)).or_insert(first_tick);
            *first = (*first).min(first_tick);
        }
        if cut || self.newest.is_none_or(|n| n < seq) {
            self.newest = Some(seq);
            self.trim()
        } else {
            Ok(())
        }
    }

    /// Something other than a chunk was sent (a put, records): a piece newer than any seen means a cut, after which
    /// the oldest pieces past the bound are dropped. A run of puts alone is bounded as a run of chunks is.
    pub(crate) fn wrote(&mut self) -> Result<(), StoreError> {
        let newest = self.tapes.keys().map_err(mem_err("listing the pieces"))?.last().copied();
        if newest.is_some_and(|n| self.newest.is_none_or(|seen| seen < n)) {
            self.newest = newest;
            return self.trim();
        }
        Ok(())
    }

    /// Drop the oldest finished pieces while the pieces hold more than the bound; the one being written stays.
    fn trim(&mut self) -> Result<(), StoreError> {
        let keys = self.tapes.keys().map_err(mem_err("listing the pieces"))?;
        let mut sizes = Vec::with_capacity(keys.len());
        for k in &keys {
            let tape = self.tapes.get(k).map_err(mem_err("listing the pieces"))?;
            sizes.push(tape.map_or(Ok(0), |t| t.size()).map_err(mem_err("sizing a piece"))?);
        }
        let mut held: u64 = sizes.iter().sum();
        let mut first = None;
        for (k, size) in keys.iter().zip(&sizes).take(keys.len().saturating_sub(1)) {
            if held <= self.bytes_max {
                break;
            }
            if self.tapes.remove(k).map_err(mem_err("dropping a piece"))? {
                held -= size;
                self.dropped_pieces += 1;
                self.dropped_bytes += size;
                first = Some(k + 1);
            }
            while self.firsts.front().is_some_and(|(seq, _)| seq <= k) {
                self.firsts.pop_front();
            }
        }
        if let Some(first) = first {
            self.lives.retain(|l| l.strong_count() > 0);
            for live in self.lives.iter().filter_map(Weak::upgrade) {
                live.drop_pieces_before(first);
            }
        }
        Ok(())
    }

    /// What the pieces hold now and what the bound dropped.
    pub(crate) fn held(&self) -> Result<MemoryHeld, StoreError> {
        let keys = self.tapes.keys().map_err(mem_err("listing the pieces"))?;
        let mut bytes = 0;
        for k in &keys {
            let tape = self.tapes.get(k).map_err(mem_err("listing the pieces"))?;
            bytes += tape.map_or(Ok(0), |t| t.size()).map_err(mem_err("sizing a piece"))?;
        }
        Ok(MemoryHeld {
            bytes,
            pieces: keys.len() as u64,
            first_piece: keys.first().copied().unwrap_or(0),
            dropped_pieces: self.dropped_pieces,
            dropped_bytes: self.dropped_bytes,
        })
    }

    /// The first tick of track `track` of run `run` in the pieces held, or of any of the run's tracks for None; None
    /// when no piece holds a chunk of it.
    pub(crate) fn first_tick(&self, run: RunId, track: Option<u64>) -> Option<i64> {
        self.firsts.iter().find_map(|(_, f)| match track {
            Some(t) => f.get(&(run, t)).copied(),
            None => f.iter().filter(|((r, _), _)| *r == run).map(|(_, t)| *t).min(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ww_tape::TapeSink;

    /// A piece `seq` of `len` bytes in `tapes`, closed: the piece before the one being written.
    fn piece(tapes: &MemPieces, seq: u64, len: usize) {
        let mut sink = tapes.create(&seq).expect("a new piece");
        sink.write_all(&vec![0u8; len]).expect("written");
        sink.close().expect("closed");
    }

    #[test]
    fn pieces_cut_by_puts_alone_are_dropped_past_the_bound() {
        let tapes = MemPieces::new();
        let bound = MemoryBound { bytes_max: 1000 };
        let mut ring = Ring::new(tapes.clone(), bound);
        for seq in 0..5 {
            piece(&tapes, seq, 400);
            // no chunk is placed: puts and records alone filled the pieces
            ring.wrote().expect("trimmed");
        }
        let held = ring.held().expect("held");
        assert!(held.bytes <= bound.bytes_max + 400, "{held:?}");
        assert_eq!((held.first_piece, held.dropped_pieces), (3, 3), "{held:?}");
    }
}
