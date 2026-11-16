//! [Chain]: one chain of tape pieces of a run, ww_tape's [PieceChain] with what the chain wrote of the describe state.

use std::path::Path;

use eventfull_core::RunId;
use ww_tape::{ALIGNMENT, ChainOptions, FinishState, Finished, PieceChain, Sticky, WriterOptions};

use crate::describe::{DescribeState, Scope};
use crate::error::StoreError;
use crate::sink::{Sinks, Writer};
use crate::write::RunOptions;

/// One chain of tape pieces: the piece being written and those before it.
pub(crate) struct Chain {
    pub(crate) scope: Scope,
    /// None once the chain ended
    pieces: Option<PieceChain<Sinks>>,
    /// The piece being written has no whole describe set yet: it gets one before its first block after the head
    full_due: bool,
    /// Additions of the describe state this chain has written ([DescribeState::len])
    seen: usize,
    /// Additions its last whole describe set held: ww_tape starts a cut's next piece with a copy of that set
    full_at: usize,
}

/// The options of chain `scope`'s pieces: a series chain of its own has its chunk payloads aligned.
pub(crate) fn chain_options(scope: Scope, options: &RunOptions) -> ChainOptions {
    ChainOptions {
        writer: WriterOptions {
            sync: options.sync,
            index: options.index,
            alignment: if let Scope::Series(_) = scope { ALIGNMENT } else { 0 },
            ..WriterOptions::default()
        },
        cut: options.cut,
    }
}

impl Chain {
    /// Start chain `number` of run `id` in `dir` (which must not exist) with its first piece: the events chain is
    /// 0, a series track's chain its track id, so each chain has its own piece ids and session tag.
    pub(crate) fn create(
        sinks: &Sinks,
        dir: &Path,
        scope: Scope,
        id: RunId,
        number: u64,
        options: &RunOptions,
    ) -> Result<Self, StoreError> {
        crate::sink::create_dir(dir)?;
        let pieces = PieceChain::create_on(*sinks, dir, id.to_tape(), number, &[], chain_options(scope, options))?;
        Ok(Chain { scope, pieces: Some(pieces), full_due: true, seen: 0, full_at: 0 })
    }

    /// Reopen chain `number` of run `id` in `dir` after its writer stopped ([PieceChain::resume_on]), every addition
    /// of the describe state up to `seen` written. None when its last piece ended already.
    pub(crate) fn resume(
        sinks: &Sinks,
        dir: &Path,
        scope: Scope,
        id: RunId,
        number: u64,
        options: &RunOptions,
        seen: usize,
    ) -> Result<Option<Self>, StoreError> {
        match PieceChain::resume_on(*sinks, dir, id.to_tape(), number, chain_options(scope, options)) {
            Ok((pieces, _)) => Ok(Some(Chain {
                scope,
                pieces: Some(pieces),
                full_due: false,
                seen,
                full_at: seen,
            })),
            Err(ww_tape::WriteError::Ended(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A chain that ended: every write is refused.
    pub(crate) fn ended(scope: Scope) -> Self {
        Chain { scope, pieces: None, full_due: false, seen: 0, full_at: 0 }
    }

    /// Whether the chain ended.
    pub(crate) fn is_ended(&self) -> bool {
        self.pieces.is_none()
    }

    fn pieces(&mut self) -> Result<&mut PieceChain<Sinks>, StoreError> {
        self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))
    }

    /// The piece being written.
    pub(crate) fn writer(&mut self) -> Result<&mut Writer, StoreError> {
        Ok(self.pieces()?.writer()?)
    }

    /// Sequence number of the piece being written.
    pub(crate) fn seq(&self) -> u64 {
        self.pieces.as_ref().map_or(0, PieceChain::seq)
    }

    /// Whether the cut policy says the current piece is full, checked before a chunk.
    pub(crate) fn cut_due(&self) -> bool {
        self.pieces.as_ref().is_some_and(PieceChain::cut_due)
    }

    /// End the current piece as continued and start the next. The next piece starts with ww_tape's copy of the last
    /// whole describe set; it gets a whole set of its own when records were added since (or `sticky`: sticky
    /// records to repeat), so it reads alone.
    pub(crate) fn cut(&mut self, sticky: bool) -> Result<(), StoreError> {
        self.pieces()?.cut_now()?;
        self.full_due = sticky || self.seen != self.full_at;
        Ok(())
    }

    /// Write what the chain has not written of the describe state: the whole set with the newest records of its
    /// sticky tracks at a piece's head, else the additions since it last wrote.
    pub(crate) fn flush_describe(&mut self, describe: &DescribeState, sticky: &[Sticky<'_>]) -> Result<(), StoreError> {
        if !self.describe_due(describe.len()) {
            return Ok(());
        }
        let (scope, full_due, seen) = (self.scope, self.full_due, self.seen);
        let writer = self.writer()?;
        let blocks = if full_due {
            describe.blocks(scope, writer.next_id(), sticky)?
        } else {
            describe.delta_blocks(scope, seen, writer.next_id())?
        };
        for b in blocks {
            writer.write_block(&b)?;
        }
        if full_due {
            self.full_at = describe.len();
        }
        self.full_due = false;
        self.seen = describe.len();
        Ok(())
    }

    /// Whether [Self::flush_describe] has anything to write.
    pub(crate) fn describe_due(&self, describe_len: usize) -> bool {
        self.full_due || self.seen != describe_len
    }

    /// Finish the last piece in `state`; every piece of the chain.
    pub(crate) fn finish(mut self, state: FinishState) -> Result<Vec<Finished>, StoreError> {
        let pieces = self.pieces.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        Ok(pieces.finish_as(state)?)
    }
}
