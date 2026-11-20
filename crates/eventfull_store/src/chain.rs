//! [Chain]: one chain of tape pieces of a run, ww_tape's [PieceChain] with the [Definitions] its files need.
//!
//! The definitions sit beside the writer under the same lock: the shared chain's under the run's shared lock, a
//! series chain's in its handle. A chain takes what the run added to its [DescribeState] before it writes
//! ([Chain::sync]), holds the definitions, and puts the run's typed items (run record, manifest, notes, abort reason)
//! in each of its pieces, so each piece reads alone.

use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use shrink_wrap::prelude::*;
use ww_tape::piece::ChainEnd;
use ww_tape::{
    ChainOptions, ClockRef, CloseReason, Closed, Definitions, Describe, DescribeError, HEAD_ENTRIES, Layout, PieceChain, WriterOptions,
};
use ww_tape_fs::Files;

use crate::describe::{DescribeState, Scope};
use crate::error::StoreError;
use crate::sink::{Out, Sinks};
use crate::write::RunOptions;

/// Puts beside a sync and a record's definitions that [Chain::cut_due] leaves room for: a state item, an abort reason.
const PUTS_MARGIN: usize = 4;

/// One chain of tape pieces: the piece being written and those before it, and the definitions they need.
pub(crate) struct Chain {
    pub(crate) scope: Scope,
    /// None once the chain ended
    pieces: Option<PieceChain<Files>>,
    /// The definitions of the run this chain's files need, given with every write
    defs: Definitions,
    /// Definitions an epoch clock waits with for its link, in the order taken
    waiting: Vec<Vec<u8>>,
    /// Additions of the describe state this chain has taken ([DescribeState::len])
    seen: usize,
    /// Sequence number of the piece the run's typed items were put in
    items_in: Option<u64>,
    /// Typed items taken since, to put in that piece
    items: Vec<Vec<u8>>,
    /// Most state entries a piece lists ([ww_tape::IndexPolicy::state_entries_max])
    state_entries_max: usize,
}

/// A finished piece of a run's chain: its file and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedPiece {
    pub path: PathBuf,
    pub piece: Closed,
}

/// The options of chain `scope`'s pieces, named for `producer`: a series chain of its own has its chunk payloads
/// aligned.
pub(crate) fn chain_options(scope: Scope, options: &RunOptions, producer: &str) -> ChainOptions {
    ChainOptions {
        writer: WriterOptions {
            sync: options.sync,
            index: options.index,
            layout: if let Scope::Series(_) = scope {
                Layout::ALIGNED
            } else {
                Layout::UNALIGNED
            },
            producer: producer.to_owned(),
            clock: options.live_log.as_ref().map_or_else(ClockRef::default, |l| l.clock.to_tape()),
            ..WriterOptions::default()
        },
        cut: options.cut,
        // a run's chain folder holds a file per piece
        tapes: ww_tape::PieceTapes::Each,
    }
}

impl Chain {
    fn with(scope: Scope, pieces: Option<PieceChain<Files>>, options: &RunOptions) -> Self {
        Self {
            scope,
            pieces,
            defs: Definitions::new(),
            waiting: Vec::new(),
            seen: 0,
            items_in: None,
            items: Vec::new(),
            state_entries_max: options.index.state_entries_max,
        }
    }

    /// Start chain `number` of run `id` in `dir` (which must not exist) with its first piece, named for `producer`:
    /// the events chain is 0, a series track's chain its track id, so each chain has its own piece ids and session
    /// tag.
    pub(crate) fn create(
        sinks: &Sinks,
        dir: &Path,
        (scope, producer): (Scope, &str),
        id: RunId,
        number: u64,
        options: &RunOptions,
    ) -> Result<Self, StoreError> {
        crate::sink::create_dir(dir)?;
        let pieces = PieceChain::create_on(sinks.at(dir), id.to_tape(), number, &[], chain_options(scope, options, producer))?;
        Ok(Self::with(scope, Some(pieces), options))
    }

    /// Reopen chain `number` of run `id` in `dir` after its writer stopped ([PieceChain::resume_on]); it takes the
    /// describe state again from its start. None when `end`, the chain's end as a reader found it, says its last
    /// piece closed already: ww_tape would write on after that close, and a run's closed chain stays closed.
    pub(crate) fn resume(
        sinks: &Sinks,
        dir: &Path,
        (scope, producer): (Scope, &str),
        (id, number): (RunId, u64),
        end: ChainEnd,
        options: &RunOptions,
    ) -> Result<Option<Self>, StoreError> {
        if matches!(end, ChainEnd::Closed { .. }) {
            return Ok(None);
        }
        let (pieces, _) = PieceChain::resume_on(sinks.at(dir), id.to_tape(), number, chain_options(scope, options, producer))?;
        Ok(Some(Self::with(scope, Some(pieces), options)))
    }

    /// A chain that ended: every write is refused.
    pub(crate) fn ended(scope: Scope) -> Self {
        Self {
            scope,
            pieces: None,
            defs: Definitions::new(),
            waiting: Vec::new(),
            seen: 0,
            items_in: None,
            items: Vec::new(),
            state_entries_max: 0,
        }
    }

    /// Whether the chain ended.
    pub(crate) fn is_ended(&self) -> bool {
        self.pieces.is_none()
    }

    fn pieces(&mut self) -> Result<&mut PieceChain<Files>, StoreError> {
        self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))
    }

    /// The piece being written, with the definitions the chain holds.
    pub(crate) fn out(&mut self) -> Result<Out<'_>, StoreError> {
        let w = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?;
        Ok(Out { w, defs: &self.defs })
    }

    /// Sequence number of the piece being written.
    pub(crate) fn seq(&self) -> u64 {
        self.pieces.as_ref().map_or(0, PieceChain::seq)
    }

    /// Whether the cut policy says the current piece is full, or it may have no room for the state entries of what
    /// comes next: [Self::sync] of a describe state of `describe_len` additions, the definitions a record of track
    /// `track` needs, and a few puts. Checked before every write, so that every cut is the run's own: ww_tape is never
    /// left to cut a piece inside a call.
    pub(crate) fn cut_due(&mut self, track: Option<u32>, describe_len: usize) -> bool {
        // each addition not taken yet makes at most one typed item; a piece without the run's items gets them all,
        // at most one per addition and the manifest
        let items = if self.items_in == Some(self.seq()) {
            self.items.len().saturating_add(describe_len.saturating_sub(self.seen))
        } else {
            describe_len.saturating_add(1)
        };
        let needs = track.map_or(0, |t| self.defs.needs(t).len());
        let puts = items.saturating_add(needs).saturating_add(PUTS_MARGIN);
        let entries_max = self.state_entries_max;
        let Some(pieces) = self.pieces.as_mut() else { return false };
        if pieces.cut_due() {
            return true;
        }
        pieces
            .writer()
            .is_ok_and(|w| w.state_entries().saturating_add(puts).saturating_add(HEAD_ENTRIES) > entries_max)
    }

    /// End the current piece as continued and start the next; [Self::sync] puts the run's typed items in it.
    pub(crate) fn cut(&mut self) -> Result<(), StoreError> {
        self.pieces()?.cut_now()?;
        self.items.clear();
        self.items_in = None;
        Ok(())
    }

    /// Whether [Self::sync] has anything to do.
    pub(crate) fn describe_due(&self, describe_len: usize) -> bool {
        self.seen != describe_len || !self.items.is_empty() || self.items_in != Some(self.seq())
    }

    /// Take what the run added to `describe` since the chain last looked: definitions held, typed items put; in a
    /// piece without the run's typed items, all of them.
    pub(crate) fn sync(&mut self, describe: &DescribeState) -> Result<(), StoreError> {
        if self.seen != describe.len() {
            let taken = describe.take(self.scope, self.seen)?;
            self.hold(taken.defs)?;
            self.items.extend(taken.items);
            self.seen = describe.len();
        }
        let seq = self.seq();
        let items = if self.items_in == Some(seq) {
            std::mem::take(&mut self.items)
        } else {
            self.items.clear();
            describe.whole_items(self.scope)?
        };
        // the piece's own writer, which never cuts: the caller made room ([Self::cut_due])
        let w = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?;
        for bytes in &items {
            let Describe::Item(item) = Describe::from_ww_bytes(bytes).map_err(StoreError::Encode)? else {
                return Err(StoreError::Describe(DescribeError::Unknown));
            };
            w.put_item(&self.defs, &item)?;
        }
        self.items_in = Some(seq);
        Ok(())
    }

    /// Hold `defs` in the chain's definitions, in order; an epoch clock (and what names it) waits for its link.
    fn hold(&mut self, defs: Vec<Vec<u8>>) -> Result<(), StoreError> {
        let mut batch = std::mem::take(&mut self.waiting);
        batch.extend(defs);
        let decoded = batch
            .iter()
            .map(|b| Describe::from_ww_bytes(b).map_err(StoreError::Encode))
            .collect::<Result<Vec<_>, _>>()?;
        if self.defs.define_all(&decoded).is_ok() {
            return Ok(());
        }
        let mut waiting = Vec::new();
        for (d, bytes) in decoded.iter().zip(&batch) {
            match self.defs.define(d) {
                Ok(()) => {}
                Err(DescribeError::EpochUnmapped { .. } | DescribeError::UnknownClock { .. }) => waiting.push(bytes.clone()),
                Err(e) => return Err(StoreError::Describe(e)),
            }
        }
        // the link may have come before the clock in the same batch
        let rest = waiting
            .iter()
            .map(|b| Describe::from_ww_bytes(b).map_err(StoreError::Encode))
            .collect::<Result<Vec<_>, _>>()?;
        if !rest.is_empty() && self.defs.define_all(&rest).is_ok() {
            return Ok(());
        }
        self.waiting = waiting;
        Ok(())
    }

    /// Close the last piece for `reason`; every piece of the chain.
    pub(crate) fn close(mut self, reason: CloseReason) -> Result<Vec<FinishedPiece>, StoreError> {
        let pieces = self.pieces.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let files = pieces.tapes().clone();
        let done = pieces.close_as(reason)?;
        Ok(done.into_iter().map(|c| FinishedPiece { path: files.path_of(c.tape), piece: c.piece }).collect())
    }
}
