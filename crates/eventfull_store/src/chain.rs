//! [Chain]: one chain of tape pieces of a run, ww_tape's [PieceChain] with the [Definitions] its files need.
//!
//! The definitions sit beside the writer under the same lock: the shared chain's under the run's shared lock, a
//! series chain's in its handle. A chain takes what the run added to its [DescribeState] before it writes
//! ([Chain::sync]), holds the definitions, and puts the run's typed items (run record, manifest, notes) in
//! each of its pieces, so each piece reads alone. At its close it puts a [Declared](eventfull_core::Declared) item for each
//! track no block of it names, so a track with no data keeps its definition ([Chain::declare]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::RunId;
use shrink_wrap::prelude::*;
use ww_tape::piece::ChainEnd;
use ww_tape::sink::{MemError, MemPieces};
use ww_tape::{
    ByteSource, ChainOptions, ClockRef, CloseReason, Closed, Definitions, Describe, DescribeError, HEAD_ENTRIES, Layout, PieceChain,
    TrackNum, WriterOptions,
};

use crate::describe::{DescribeState, Scope};
use crate::error::{Refused, StoreError};
use crate::live::LiveRun;
use crate::sink::{Out, RunTapes, SinkError, Sinks};
use crate::write::RunOptions;

/// Puts beside a sync and a record's definitions that [Chain::cut_due] leaves room for: a state item, the facts that end a session.
const PUTS_MARGIN: usize = 4;

/// One chain of tape pieces: the piece being written and those before it, and the definitions they need.
pub(crate) struct Chain {
    pub(crate) scope: Scope,
    /// None once the chain ended
    pieces: Option<PieceChain<RunTapes>>,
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
    /// The bound of a chain in memory, None for files
    ring: Option<Ring>,
    /// Tracks a block of the chain names, so their definitions are in its files: those written this session and
    /// those its files held when it was reopened
    named: BTreeSet<u32>,
    /// A reopened chain cuts before its first write ([Self::cut_later])
    cut_pending: bool,
}

/// The bound of a run kept in memory ([RunWriter::create_in_memory](crate::RunWriter::create_in_memory)).
///
/// It bounds the bytes of the run's pieces: past it at a cut, the oldest pieces are dropped, and held bytes stay at
/// most the bound plus the piece being written. A piece is cut at [RunOptions::cut](crate::RunOptions::cut) bytes,
/// an eighth of the bound or [MEMORY_PIECE_BYTES_MAX], whichever is least. What the writer and each reader in the
/// process keep per chunk, block, record or piece (verdict cells, group sums, chunk lists, directories, caches) goes
/// when its piece is dropped, so the process's memory stops growing once the bound is first reached, but for the
/// entry ww_tape keeps for each piece ever cut (CORE-99). The bound does not cover what stays per track or per
/// definition, the caches' own bounds ([ChunkCache](crate::ChunkCache),
/// [SERIES_BLOCKS_KEPT](crate::SERIES_BLOCKS_KEPT)) filled with pieces held, the open chunks, live snapshots a
/// caller keeps (each holds what it names), nor the pieces a reader not refreshed since a drop still holds: a
/// [MemoryChain](crate::MemoryChain) lets go of them at its next rescan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBound {
    /// Bytes the run's pieces may hold, at least [MEMORY_BYTES_MIN].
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

/// Least [MemoryBound::bytes_max]: 1 MiB, eight pieces of 128 KiB, each more than a piece's head and definitions.
pub const MEMORY_BYTES_MIN: u64 = 1 << 20;

/// Most bytes a piece of a run kept in memory is cut at: 1 MiB, so a drop lets go of a bounded part of the run
/// whatever its bound.
pub const MEMORY_PIECE_BYTES_MAX: u64 = 1 << 20;

impl Default for MemoryBound {
    fn default() -> Self {
        Self { bytes_max: MEMORY_BYTES_DEFAULT }
    }
}

/// What a run kept in memory holds now and what its bound dropped ([RunWriter::memory_held](crate::RunWriter::memory_held)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryHeld {
    /// Bytes of the pieces held, the one being written too.
    pub bytes: u64,
    /// Pieces held.
    pub pieces: u64,
    /// The seq of the oldest piece held: pieces before it were dropped.
    pub first_piece: u64,
    /// Pieces dropped, oldest first, since the run started.
    pub dropped_pieces: u64,
    /// Bytes of the pieces dropped.
    pub dropped_bytes: u64,
}

/// The pieces of a chain in memory, its oldest dropped at a cut while they hold more than the bound.
pub(crate) struct Ring {
    tapes: MemPieces,
    bytes_max: u64,
    dropped_pieces: u64,
    dropped_bytes: u64,
    /// For each piece held, oldest first: its seq and the first tick of each track with a chunk in it, by track id
    firsts: VecDeque<(u64, BTreeMap<u64, i64>)>,
    /// What readers in the writer's process see of the run: its tracks drop the chunks of the pieces dropped
    live: Arc<LiveRun>,
}

fn mem_err(what: &'static str) -> impl FnOnce(MemError) -> StoreError {
    move |e| StoreError::Write(ww_tape::WriteError::Sink { what, error: SinkError::Memory(e) })
}

impl Ring {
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
            self.live.drop_pieces_before(first);
        }
        Ok(())
    }

    fn held(&self) -> Result<MemoryHeld, StoreError> {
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

    /// The first tick of track `id` in the pieces held; None when none holds a chunk of it.
    fn first_tick(&self, id: u64) -> Option<i64> {
        self.firsts.iter().find_map(|(_, f)| f.get(&id).copied())
    }

    /// The first tick of any track in the pieces held.
    fn first_tick_any(&self) -> Option<i64> {
        self.firsts.iter().find_map(|(_, f)| f.values().min().copied())
    }
}

/// A closed piece of a run's chain: its file and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedPiece {
    /// Its file; None for a piece in memory.
    pub path: Option<PathBuf>,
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
            // every CRC and hash at once: range hashes, checkpoints and chunk verdicts read them from the index
            integrity: ww_tape::Integrity::Full,
            ..WriterOptions::default()
        },
        cut: options.cut,
        // a run's chain folder holds a file per piece
        tapes: ww_tape::PieceTapes::Each,
    }
}

impl Chain {
    fn with(scope: Scope, pieces: Option<PieceChain<RunTapes>>, options: &RunOptions) -> Self {
        Self {
            scope,
            pieces,
            defs: Definitions::new(),
            waiting: Vec::new(),
            seen: 0,
            items_in: None,
            items: Vec::new(),
            state_entries_max: usize::try_from(options.index.state_entries_max.get()).unwrap_or(usize::MAX),
            ring: None,
            named: BTreeSet::new(),
            cut_pending: false,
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

    /// Start chain `number` of run `id` in memory, its pieces cut as [MemoryBound] says and its oldest
    /// dropped past it, and with them their chunks from the lists of `live`; the pieces are kept in `tapes`.
    pub(crate) fn create_in_memory(
        (tapes, bound, live): (MemPieces, MemoryBound, Arc<LiveRun>),
        (scope, producer): (Scope, &str),
        id: RunId,
        number: u64,
        options: &RunOptions,
    ) -> Result<Self, StoreError> {
        let mut chain_options = chain_options(scope, options, producer);
        if bound.bytes_max < MEMORY_BYTES_MIN {
            return Err(StoreError::Refused(Refused::MemoryBoundTooSmall { bytes_max: bound.bytes_max }));
        }
        let cut = chain_options.cut.bytes;
        let most = bound.piece_bytes_max();
        // 0 asks for no cut by size; a memory chain still cuts where its bound's piece ends
        chain_options.cut.bytes = exact_units::Bytes::new(if cut.get() == 0 { most } else { cut.get().min(most) });
        let pieces = PieceChain::create_on(RunTapes::Memory(tapes.clone()), id.to_tape(), number, &[], chain_options)?;
        let mut chain = Self::with(scope, Some(pieces), options);
        chain.ring = Some(Ring {
            tapes,
            bytes_max: bound.bytes_max,
            dropped_pieces: 0,
            dropped_bytes: 0,
            firsts: VecDeque::from([(0, BTreeMap::new())]),
            live,
        });
        Ok(chain)
    }

    /// What the chain holds in memory and what its bound dropped; None for files.
    pub(crate) fn memory_held(&self) -> Option<Result<MemoryHeld, StoreError>> {
        self.ring.as_ref().map(Ring::held)
    }

    /// The pieces of a chain in memory; None for files.
    pub(crate) fn memory_tapes(&self) -> Option<&MemPieces> {
        self.ring.as_ref().map(|r| &r.tapes)
    }

    /// The first tick of track `id` in the pieces a chain in memory holds, or of any track for None; None for files
    /// and when no piece holds a chunk.
    pub(crate) fn memory_first_tick(&self, id: Option<u64>) -> Option<i64> {
        let ring = self.ring.as_ref()?;
        match id {
            Some(id) => ring.first_tick(id),
            None => ring.first_tick_any(),
        }
    }

    /// Resume chain `number` of run `id` in `dir` after its writer stopped ([PieceChain::resume_on]); it takes the
    /// describe state again from its start. None when `end`, the chain's end as a reader found it, says its last
    /// piece closed already: a recovery has nothing to do there.
    pub(crate) fn resume(
        sinks: &Sinks,
        dir: &Path,
        scope: (Scope, &str),
        run: (RunId, u64),
        end: ChainEnd,
        options: &RunOptions,
    ) -> Result<Option<Self>, StoreError> {
        if matches!(end, ChainEnd::Closed { .. }) {
            return Ok(None);
        }
        Self::reopen(sinks, dir, scope, run, options).map(Some)
    }

    /// Reopen chain `number` of run `id` in `dir` to write on: after its last close, or after its last good block when
    /// it has none ([PieceChain::resume_on]); it takes the describe state again from its start.
    pub(crate) fn reopen(
        sinks: &Sinks,
        dir: &Path,
        (scope, producer): (Scope, &str),
        (id, number): (RunId, u64),
        options: &RunOptions,
    ) -> Result<Self, StoreError> {
        let (pieces, _) = PieceChain::resume_on(sinks.at(dir), id.to_tape(), number, chain_options(scope, options, producer))?;
        Ok(Self::with(scope, Some(pieces), options))
    }

    /// A chain its writer closed: every write is refused.
    pub(crate) fn closed(scope: Scope) -> Self {
        Self {
            scope,
            pieces: None,
            defs: Definitions::new(),
            waiting: Vec::new(),
            seen: 0,
            items_in: None,
            items: Vec::new(),
            state_entries_max: 0,
            ring: None,
            named: BTreeSet::new(),
            cut_pending: false,
        }
    }

    /// Whether its writer closed the chain.
    pub(crate) fn is_closed(&self) -> bool {
        self.pieces.is_none()
    }

    /// The piece being written, with the definitions the chain holds.
    pub(crate) fn out(&mut self) -> Result<Out<'_>, StoreError> {
        let w = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?;
        let firsts = self.ring.as_mut().and_then(|r| r.firsts.back_mut()).map(|(_, f)| f);
        Ok(Out { w, defs: &self.defs, firsts, named: &mut self.named })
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
        if self.cut_pending {
            return self.pieces.is_some();
        }
        // each addition not taken yet makes at most one typed item; a piece without the run's items gets them all,
        // at most one per addition and the manifest
        let items = if self.items_in == Some(self.seq()) {
            self.items.len().saturating_add(describe_len.saturating_sub(self.seen))
        } else {
            describe_len.saturating_add(1)
        };
        let needs = track.and_then(TrackNum::try_new).map_or(0, |t| self.defs.needs(t).len());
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
        let pieces = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        pieces.cut_now(&self.defs)?;
        self.cut_pending = false;
        self.items.clear();
        self.items_in = None;
        let seq = self.seq();
        if let Some(ring) = self.ring.as_mut() {
            ring.firsts.push_back((seq, BTreeMap::new()));
            ring.trim()?;
        }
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
        if crate::describe::hold(&mut self.defs, &decoded).is_ok() {
            return Ok(());
        }
        let mut waiting = Vec::new();
        for (d, bytes) in decoded.iter().zip(&batch) {
            match crate::describe::hold(&mut self.defs, core::slice::from_ref(d)) {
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
        if !rest.is_empty() && crate::describe::hold(&mut self.defs, &rest).is_ok() {
            return Ok(());
        }
        self.waiting = waiting;
        Ok(())
    }

    /// Cut before the next write, which [Self::cut_due] says: a reopened chain's piece holds no item trees or summaries
    /// a writer could go on with, so what is written gets a piece of its own. A session that writes nothing closes in
    /// the piece it reopened ([Self::close_in_place]).
    pub(crate) fn cut_later(&mut self) {
        self.cut_pending = true;
    }

    /// At a close, drop a cut still pending: nothing was written since the reopen, and what the close puts (typed
    /// items, facts) needs no piece of its own.
    pub(crate) fn close_in_place(&mut self) {
        self.cut_pending = false;
    }

    /// Record that the chain's files hold the definitions of `tracks`: a reopened chain's, as its reader found them.
    pub(crate) fn named(&mut self, tracks: impl IntoIterator<Item = u32>) {
        self.named.extend(tracks);
    }

    /// The tracks the chain holds that no block of it names, but the store's own (live log, facts).
    fn unnamed(&self) -> Vec<u32> {
        let own = [crate::livelog::LIVE_LOG_TRACK, crate::facts::FACT_TRACK];
        self.defs
            .tracks()
            .map(TrackNum::get)
            .filter(|t| !self.named.contains(t) && !own.contains(t))
            .collect()
    }

    /// Whether the piece lacks room for what a close puts: [Self::declare]'s items and the facts.
    pub(crate) fn close_cut_due(&mut self) -> bool {
        let declared = if self.ring.is_some() { 0 } else { self.unnamed().len() };
        let entries_max = self.state_entries_max;
        let Some(pieces) = self.pieces.as_mut() else { return false };
        pieces.cut_due()
            || pieces.writer().is_ok_and(|w| {
                w.state_entries().saturating_add(declared).saturating_add(PUTS_MARGIN).saturating_add(HEAD_ENTRIES) > entries_max
            })
    }

    /// Put a [Declared](eventfull_core::Declared) item for each track the chain holds that no block of it names: its
    /// definitions would be lost at the close else. None for a chain in memory, which is never reopened. Room made by
    /// the caller ([Self::close_cut_due]). A damaged block that holds a track's item loses that track: its reader
    /// reports the damage and lists no such track.
    pub(crate) fn declare(&mut self) -> Result<(), StoreError> {
        if self.ring.is_some() {
            return Ok(());
        }
        for track in self.unnamed() {
            let definitions = self
                .defs
                .needs(TrackNum::new(track))
                .iter()
                .filter_map(|slot| self.defs.get(slot))
                .map(<[u8]>::to_vec)
                .collect();
            let bytes = crate::describe::declared_record(&eventfull_core::DeclaredOwned { definitions })?;
            let Describe::Item(item) = Describe::from_ww_bytes(&bytes).map_err(StoreError::Encode)? else {
                return Err(StoreError::Describe(DescribeError::Unknown));
            };
            let w = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?;
            w.put_item(&self.defs, &item)?;
        }
        Ok(())
    }

    /// Close the last piece for `reason`; every piece of the chain.
    pub(crate) fn close(mut self, reason: CloseReason) -> Result<Vec<ClosedPiece>, StoreError> {
        let pieces = self.pieces.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let files = pieces.store().clone();
        let done = pieces.close_as(reason)?;
        Ok(done.into_iter().map(|c| ClosedPiece { path: files.path_of(c.tape), piece: c.piece }).collect())
    }
}
