//! [Chain]: one chain of tape pieces of a result, written over ww_tape's `TapeWriter`.
//!
//! ww_tape's `PieceChain` does the same but has no finish in another state than complete and no query whether a cut
//! is due before the next chunk; P2401#15nov-2301 adds both, and this module then gives way to it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eventfull_core::ResultId;
use ww_tape::piece::piece_name;
use ww_tape::{ALIGNMENT, CutPolicy, FinishState, Finished, PieceHead, PieceId, PieceIdent, RunTag, Sticky, TapeWriter};

use crate::describe::{DescribeState, Scope};
use crate::error::{StoreError, io};
use crate::write::ResultOptions;

/// One chain of tape pieces: the piece being written and those before it.
pub(crate) struct Chain {
    pub(crate) scope: Scope,
    pub(crate) dir: PathBuf,
    /// None once the chain failed or ended
    pub(crate) writer: Option<TapeWriter>,
    pub(crate) seq: u64,
    pub(crate) chunks: u64,
    pub(crate) started: Instant,
    pub(crate) finished: Vec<Finished>,
    /// The describe set changed since it was last written to this chain; it is written before the next chunk or the
    /// finish
    pub(crate) describe_dirty: bool,
    /// The manifest grew since the describe set was last written to this chain; the next piece and the finish get a
    /// new set
    pub(crate) manifest_stale: bool,
}

impl Chain {
    /// Start chain `number` of result `id` in `dir` (which must not exist) with its first piece: the events chain is
    /// 0, a series track's chain its track id, so each chain has its own piece ids and run tag.
    pub(crate) fn create(dir: PathBuf, scope: Scope, id: ResultId, number: u64, options: &ResultOptions) -> Result<Self, StoreError> {
        std::fs::create_dir(&dir).map_err(io("creating a chain folder", &dir))?;
        let mut writer = TapeWriter::create(&dir.join(piece_name(0)), options.sync)?;
        writer.set_index_policy(options.index);
        if let Scope::Series(_) = scope {
            writer.set_alignment(ALIGNMENT)?;
        }
        let tape_id = id.to_tape();
        writer.begin_piece(
            &PieceHead {
                ident: PieceIdent { id: PieceId::first_of(&tape_id, number), result: tape_id, seq: 0 },
                prev: None,
                // a new file: no run before it
                prev_run: RunTag::NONE,
            },
            &[],
        )?;
        Ok(Chain {
            scope,
            dir,
            writer: Some(writer),
            seq: 0,
            chunks: 0,
            started: Instant::now(),
            finished: Vec::new(),
            describe_dirty: true,
            manifest_stale: false,
        })
    }

    pub(crate) fn writer(&mut self) -> Result<&mut TapeWriter, StoreError> {
        self.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))
    }

    pub(crate) fn cut_due(&mut self, c: &CutPolicy) -> Result<bool, StoreError> {
        let bytes = self.writer()?.bytes();
        Ok((c.bytes > 0 && bytes >= c.bytes)
            || (c.chunks > 0 && self.chunks >= c.chunks)
            || c.interval.is_some_and(|t: Duration| self.started.elapsed() >= t))
    }

    /// End the current piece as continued and start the next.
    pub(crate) fn cut(&mut self) -> Result<(), StoreError> {
        let next_path = self.dir.join(piece_name(self.seq + 1));
        let current = self.writer.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let (done, next) = current.cut(&next_path)?;
        self.finished.push(done);
        self.writer = Some(next);
        self.seq += 1;
        self.chunks = 0;
        self.started = Instant::now();
        if self.manifest_stale {
            self.describe_dirty = true;
        }
        Ok(())
    }

    /// Write the chain's describe set when it changed, with the newest records of its sticky tracks.
    pub(crate) fn flush_describe(&mut self, describe: &DescribeState, sticky: &[Sticky<'_>]) -> Result<(), StoreError> {
        if self.describe_dirty {
            let writer = self.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
            for b in describe.blocks(self.scope, writer.next_id(), sticky)? {
                writer.write_block(&b)?;
            }
            self.describe_dirty = false;
            self.manifest_stale = false;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self, state: FinishState) -> Result<Vec<Finished>, StoreError> {
        let writer = self.writer.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        self.finished.push(writer.finish_as(state)?);
        Ok(self.finished)
    }
}
