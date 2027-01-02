//! [Chain]: one track of a run in a chain of tape pieces of its own, ww_tape's [PieceChain] with the [Definitions] it needs: a
//! stream file, or a folder with a file per piece where a keep rule may let go of pieces (CORE-277).
//!
//! The definitions sit beside the writer in the series' handle. A chain takes what the run added to its [DescribeState] before it writes
//! ([Chain::sync]), holds the definitions, and puts the run's typed items (run record, manifest,
//! notes) in each of its pieces, so each piece reads alone. At its close it puts a [Declared](eventfull_core::Declared) item for each
//! track no block of it names, so a track with no data keeps its definition ([Chain::declare]).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use shrink_wrap::prelude::*;
use ww_tape::{
    ChainOptions, ClockRef, CloseReason, Closed, Definitions, Deletable, Deleted, Describe, DescribeError, DescribeOwned, HEAD_ENTRIES,
    Layout, PieceChain, TrackNum, WriterOptions,
};

use crate::describe::{DescribeState, Scope, Seen};
use crate::error::StoreError;
use crate::held_pieces::HeldPieces;
use crate::marks::Marks;
use crate::sink::{Out, RunTapes, SinkError};
use crate::write::RunOptions;

/// Puts beside a sync and a record's definitions that [Chain::cut_due] leaves room for: a state item, the facts that end a session.
const PUTS_MARGIN: usize = 4;

/// One chain of tape pieces: the piece being written and those before it, and the definitions they need.
pub(crate) struct Chain {
    pub(crate) scope: Scope,
    /// The number the chain's files give its one track: the run's own of a chain begun, the files' own of one taken again,
    /// whose run may number the track otherwise
    track: TrackNum,
    /// None once the chain ended
    pieces: Option<PieceChain<RunTapes>>,
    /// The definitions of the run this chain's files need, given with every write
    defs: Definitions,
    /// Definitions an epoch clock waits with for its link, in the order taken
    waiting: Vec<Vec<u8>>,
    /// How much of the describe state this chain has taken ([DescribeState::seen])
    seen: Seen,
    /// Sequence number of the piece the run's typed items were put in
    items_in: Option<u64>,
    /// Typed items taken since, to put in that piece
    items: Vec<Vec<u8>>,
    /// Most state entries a piece lists ([ww_tape::IndexPolicy::state_entries_max])
    state_entries_max: usize,
    /// Tracks a block of the chain names, so their definitions are in its files: those written this session and
    /// those its files held when it was reopened
    named: BTreeSet<u32>,
    /// Bytes lost in the file may have held items of its track, so the writer waits for the number of the next
    is_unproven: bool,
}

/// A closed piece of a run's chain: its file and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedPiece {
    /// Its file; None for a piece in memory.
    pub path: Option<PathBuf>,
    pub piece: Closed,
}

/// How the writer of a piece in memory copies its definitions and state items near their first record: never. A near
/// copy keeps a file readable past a lost sector (ww_tape's TRACK-12); a piece in memory loses none, and a copy of
/// eventfull_core's bundle in each piece would take a share of the bound.
/// Once spilled, the writer copies as that of a file (CORE-198).
pub(crate) fn memory_near_policy() -> ww_tape::NearPolicy {
    let never = exact_units::Bytes::new(u64::MAX);
    ww_tape::NearPolicy {
        copy_first: never,
        copy_spacing: never,
        ..ww_tape::NearPolicy::default()
    }
}

/// The options of a stream file's pieces of `scope`, named for `producer`: its chunk payloads aligned, every piece
/// in its one file.
pub(crate) fn chain_options(scope: Scope, options: &RunOptions, producer: &str) -> ChainOptions {
    ChainOptions {
        writer: options.outlasts.applied(WriterOptions {
            sync: options.sync,
            index: options.index,
            layout: if let Scope::Stream(_) | Scope::Memory(_) | Scope::Pieces(_) = scope {
                Layout::ALIGNED
            } else {
                Layout::UNALIGNED
            },
            producer: producer.to_owned(),
            clock: options.live_log.as_ref().map_or_else(ClockRef::default, |l| l.clock.to_tape()),
            // every CRC and hash at once: range hashes, checkpoints and chunk verdicts read them from the index
            integrity: ww_tape::Integrity::Full,
            ..WriterOptions::default()
        }),
        cut: options.cut,
        tapes: ww_tape::PieceTapes::One,
    }
}

/// Make the folder `dir`, and the project's folder around it where it is missing; their names outlast a power failure, as what
/// the folder holds is data.
fn make_folder(dir: &Path) -> Result<(), StoreError> {
    let around = dir.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(around).map_err(crate::error::io("making the project's folder", around))?;
    std::fs::create_dir(dir).map_err(crate::error::io("making a track's folder", dir))?;
    for dir in around.parent().into_iter().chain([around]) {
        crate::project::compact::sync_folder(dir)?;
    }
    Ok(())
}

/// The numbers of the two clocks of definition `def`; None for one that is no map.
fn map_clocks(def: &[u8]) -> Option<(u32, u32)> {
    match Describe::from_ww_bytes(def) {
        Ok(Describe::Map(m)) => Some((m.from.get(), m.to.get())),
        _ => None,
    }
}

impl Chain {
    fn with((scope, track): (Scope, TrackNum), pieces: Option<PieceChain<RunTapes>>, options: &RunOptions) -> Self {
        Self {
            scope,
            track,
            pieces,
            defs: Definitions::new(),
            waiting: Vec::new(),
            seen: Seen::default(),
            items_in: None,
            items: Vec::new(),
            state_entries_max: usize::try_from(options.index.state_entries_max.get()).unwrap_or(usize::MAX),
            named: BTreeSet::new(),
            is_unproven: false,
        }
    }

    /// Start the stream file at `path` (which must not exist) for series track `number` of run `id`, its pieces named
    /// for `producer`, its folder made when missing: the track id is the chain's number, so the file has its own piece
    /// ids and session tag.
    pub(crate) fn create_stream(
        (path, marks): (&Path, Marks),
        (scope, track, producer): (Scope, TrackNum, &str),
        id: RunId,
        number: u64,
        options: &RunOptions,
    ) -> Result<Self, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(crate::error::io("making the project's folder", dir))?;
        }
        let tapes = RunTapes::file(path, marks);
        let pieces = PieceChain::create_on(tapes, id.to_tape(), number, &[], chain_options(scope, options, producer))?;
        Ok(Self::with((scope, track), Some(pieces), options))
    }

    /// Start the memory chain of series track `number` of run `id` in `tapes`, a memory tape per piece, its pieces
    /// named for `producer` and cut at `piece_bytes` at most: the track id is the chain's number, as a stream file's.
    pub(crate) fn create_memory(
        tapes: crate::sink::MemTapes,
        (scope, track, producer): (Scope, TrackNum, &str),
        (id, number): (RunId, u64),
        options: &RunOptions,
        piece_bytes: u64,
    ) -> Result<Self, StoreError> {
        let chain = Self::memory_options((scope, producer), options, piece_bytes);
        let pieces = PieceChain::create_on(RunTapes::Memory(tapes), id.to_tape(), number, &[], chain)?;
        Ok(Self::with((scope, track), Some(pieces), options))
    }

    /// Take the memory chain that [Self::create_memory] made with the same arguments again, its writer closed: its last piece
    /// goes on after its last whole block.
    pub(crate) fn resume_memory(
        tapes: crate::sink::MemTapes,
        (scope, track, producer): (Scope, TrackNum, &str),
        (id, number): (RunId, u64),
        options: &RunOptions,
        piece_bytes: u64,
    ) -> Result<Self, StoreError> {
        let chain = Self::memory_options((scope, producer), options, piece_bytes);
        let (pieces, _) = PieceChain::resume_on(RunTapes::Memory(tapes), id.to_tape(), number, chain)?;
        Ok(Self::with((scope, track), Some(pieces), options))
    }

    /// Start the folder `dir` (which must not exist) of piece files for track `track` of run `id`, its pieces named for `producer`
    /// and cut at `piece_bytes`: the track id is the chain's number, as a stream file's.
    pub(crate) fn create_folder(
        (dir, marks): (&Path, Marks),
        (scope, track, producer): (Scope, TrackNum, &str),
        (id, number): (RunId, u64),
        options: &RunOptions,
        piece_bytes: u64,
    ) -> Result<Self, StoreError> {
        make_folder(dir)?;
        let tapes = RunTapes::track_folder(dir, 0, HeldPieces::default(), marks);
        let pieces =
            PieceChain::create_on(tapes, id.to_tape(), number, &[], Self::folder_options((scope, producer), options, piece_bytes))?;
        Ok(Self::with((scope, track), Some(pieces), options))
    }

    /// Take the folder that [Self::create_folder] made again, its writer stopped: its last piece goes on after its last whole
    /// block. Of its pieces none before `from` is looked at.
    pub(crate) fn resume_folder(
        (dir, from, marks): (&Path, u64, Marks),
        (scope, track, producer): (Scope, TrackNum, &str),
        (id, number): (RunId, u64),
        options: &RunOptions,
        piece_bytes: u64,
    ) -> Result<Self, StoreError> {
        let tapes = RunTapes::track_folder(dir, from, HeldPieces::default(), marks);
        let (pieces, resumed) =
            PieceChain::resume_on(tapes, id.to_tape(), number, Self::folder_options((scope, producer), options, piece_bytes))?;
        let is_unproven = resumed.items_unproven.contains(&track);
        Ok(Self { is_unproven, ..Self::with((scope, track), Some(pieces), options) })
    }

    /// How the chain of a folder cuts its pieces: at `piece_bytes`, which its track's rule asks for, whatever the run's other
    /// chains do.
    fn folder_options((scope, producer): (Scope, &str), options: &RunOptions, piece_bytes: u64) -> ChainOptions {
        let mut chain = chain_options(scope, options, producer);
        chain.tapes = ww_tape::PieceTapes::Each;
        chain.cut.bytes = exact_units::Bytes::new(piece_bytes);
        chain
    }

    /// The pieces of a folder's chain that are in memory; of another chain none, ever.
    pub(crate) fn held_pieces(&self) -> HeldPieces {
        self.pieces.as_ref().and_then(|p| p.store().held_pieces()).cloned().unwrap_or_default()
    }

    /// Name the closed pieces `seqs` as removed in the piece being written: the close of the next cut, or of the chain, holds the
    /// rows. None of them is deleted before that close is on the disk.
    pub(crate) fn name_removed(&mut self, seqs: &[u64]) -> Result<(), StoreError> {
        let pieces = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let closed = pieces.closed();
        let is_there = |seq: &u64| closed.iter().any(|c| c.tape == *seq);
        let seqs: Vec<u64> = seqs.iter().copied().filter(is_there).collect();
        Ok(pieces.name_removed(&seqs)?)
    }

    /// The pieces named as removed whose rows are on the disk, to delete; None when there are none.
    pub(crate) fn take_deletable(&mut self) -> Option<Deletable<u64>> {
        self.pieces.as_mut()?.take_deletable()
    }

    /// Take back what came of a [Self::take_deletable].
    pub(crate) fn deleted(&mut self, deleted: Deleted<u64, SinkError>) {
        if let Some(pieces) = &mut self.pieces {
            pieces.deleted(deleted);
        }
    }

    /// Whether an earlier removal left pieces that the chain names.
    pub(crate) fn has_left(&self) -> bool {
        self.pieces.as_ref().is_some_and(|p| !p.left().is_empty())
    }

    /// The pieces `seqs` apart: those before the chain's first, which no close of it names as a piece after them was lost, and the
    /// others.
    pub(crate) fn split_before(&self, seqs: Vec<u64>) -> (Vec<u64>, Vec<u64>) {
        let first = self
            .pieces
            .as_ref()
            .map(|p| p.closed().iter().chain(p.left()).map(|c| c.tape).min().unwrap_or(p.seq()));
        seqs.into_iter().partition(|seq| first.is_some_and(|first| *seq < first))
    }

    /// Name those of the pieces `seqs` that are closed as removed, and delete them with those that an earlier removal left, at
    /// once: a close of its own holds the rows first. Those whose delete failed are left, and why.
    pub(crate) fn remove(&mut self, seqs: &[u64]) -> Result<Option<(Vec<u64>, StoreError)>, StoreError> {
        let pieces = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let closed: BTreeSet<u64> = pieces.closed().iter().map(|c| c.tape).collect();
        let left = pieces.left().iter().map(|c| c.tape);
        let all: BTreeSet<u64> = seqs.iter().copied().filter(|seq| closed.contains(seq)).chain(left).collect();
        if all.is_empty() {
            return Ok(None);
        }
        let all: Vec<u64> = all.into_iter().collect();
        let left = pieces.remove(&all)?;
        Ok(left.map(|l| (l.pieces.iter().map(|c| c.tape).collect(), crate::error::sink_err(l.error))))
    }

    /// How a memory chain cuts its pieces, at `piece_bytes` at the latest.
    fn memory_options((scope, producer): (Scope, &str), options: &RunOptions, piece_bytes: u64) -> ChainOptions {
        let mut chain = chain_options(scope, options, producer);
        chain.tapes = ww_tape::PieceTapes::Each;
        chain.writer.near = memory_near_policy();
        // 0 asks for no cut by size; a memory chain still cuts where the bound's piece ends
        let bytes = chain.cut.bytes.get();
        chain.cut.bytes = exact_units::Bytes::new(if bytes == 0 { piece_bytes } else { bytes.min(piece_bytes) });
        chain
    }

    /// Take the stream file at `path` of series track `number` of run `id` again, its writer stopped without closing
    /// it: its last piece resumed after its last whole block ([PieceChain::resume_on]).
    pub(crate) fn resume_stream(
        (path, marks): (&Path, Marks),
        (scope, track, producer): (Scope, TrackNum, &str),
        id: RunId,
        number: u64,
        options: &RunOptions,
    ) -> Result<Self, StoreError> {
        let tapes = RunTapes::file(path, marks);
        let (pieces, resumed) = PieceChain::resume_on(tapes, id.to_tape(), number, chain_options(scope, options, producer))?;
        let is_unproven = resumed.items_unproven.contains(&track);
        Ok(Self { is_unproven, ..Self::with((scope, track), Some(pieces), options) })
    }

    /// Whether the chain's writer waits for the number of its track's next item ([Self::go_on_at]).
    pub(crate) fn is_unproven(&self) -> bool {
        self.is_unproven
    }

    /// Go on at item `next` of the chain's track, which the caller knows to be proven. The chain holds the track's definition. The
    /// items between its last one and that are left out: a stop lost them, or none has their number.
    pub(crate) fn go_on_at(&mut self, next: u64) -> Result<(), StoreError> {
        let w = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?;
        if next > w.next_item(&self.defs, self.track).get() || !w.next_item_proven(&self.defs, self.track) {
            w.accept_next_item(&self.defs, self.track, ww_tape::ItemNum::new(next))?;
        }
        self.is_unproven = false;
        Ok(())
    }

    /// Cut pieces at `bytes`, past the definitions each starts with, from the next chunk on.
    pub(crate) fn set_piece_bytes(&mut self, bytes: u64) {
        if let Some(pieces) = self.pieces.as_mut() {
            let mut cut = pieces.cut_policy();
            cut.bytes = exact_units::Bytes::new(bytes);
            pieces.set_cut_policy(cut);
        }
    }

    /// The number the chain's files give its track: its chunks and summaries are written under it.
    pub(crate) fn track(&self) -> TrackNum {
        self.track
    }

    /// The piece being written, with the definitions the chain holds.
    pub(crate) fn out(&mut self) -> Result<Out<'_>, StoreError> {
        let w = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?;
        Ok(Out { w, defs: &self.defs, named: &mut self.named })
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
            self.items.len().saturating_add(describe_len.saturating_sub(self.seen.added))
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
        self.items.clear();
        self.items_in = None;
        Ok(())
    }

    /// Put the definitions of `tracks`, which hold no data yet: a reader of the chain knows them before their first
    /// chunk.
    pub(crate) fn put_definitions(&mut self, tracks: &[ww_tape::TrackNum]) -> Result<(), StoreError> {
        let pieces = self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        pieces.put_definitions(&self.defs, tracks)?;
        Ok(())
    }

    /// Bring what is written of the piece being written to the disk.
    pub(crate) fn sync_bytes(&mut self) -> Result<(), StoreError> {
        Ok(self.pieces.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?.writer()?.sync()?)
    }

    /// Whether [Self::sync] has anything to do for a describe state of `now`.
    pub(crate) fn describe_due(&self, now: Seen) -> bool {
        self.seen != now || !self.items.is_empty() || self.items_in != Some(self.seq())
    }

    /// Take what the run added to `describe` since the chain last looked: definitions held, typed items put; in a
    /// piece without the run's typed items, all of them.
    pub(crate) fn sync(&mut self, describe: &DescribeState) -> Result<(), StoreError> {
        if self.seen != describe.seen() {
            let mut taken = describe.take(self.scope, self.seen)?;
            self.number_track(&mut taken.defs)?;
            self.hold(taken.defs)?;
            self.items.extend(taken.items);
            self.seen = describe.seen();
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

    /// Give the chain's one track, where `defs` define it, its number in the chain's files. The live log's track, which every
    /// chain defines too, keeps its own.
    fn number_track(&self, defs: &mut [Vec<u8>]) -> Result<(), StoreError> {
        let (Scope::Stream(own) | Scope::Memory(own) | Scope::Pieces(own)) = self.scope else {
            return Ok(());
        };
        if own == self.track.get() {
            return Ok(());
        }
        for bytes in defs {
            if let DescribeOwned::Track(mut def) = DescribeOwned::from_ww_bytes_owned(bytes).map_err(StoreError::Encode)?
                && def.number.get() == own
            {
                def.number = self.track;
                *bytes = DescribeOwned::Track(def).to_ww_bytes_owned().map_err(StoreError::Encode)?;
            }
        }
        Ok(())
    }

    /// Hold `defs` in the chain's definitions, in order; an epoch clock (and what names it) waits for its link.
    fn hold(&mut self, defs: Vec<Vec<u8>>) -> Result<(), StoreError> {
        let mut batch = std::mem::take(&mut self.waiting);
        // a map that waits gives way to a newer one of its two clocks, so what waits stays bounded
        let newer: BTreeSet<_> = defs.iter().filter_map(|d| map_clocks(d)).collect();
        batch.retain(|d| map_clocks(d).is_none_or(|clocks| !newer.contains(&clocks)));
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

    /// The tracks the stream file holds that no block of it names.
    fn unnamed(&self) -> Vec<u32> {
        self.defs.tracks().map(TrackNum::get).filter(|t| !self.named.contains(t)).collect()
    }

    /// Whether the piece lacks room for what a close puts: [Self::declare]'s items and the facts.
    pub(crate) fn close_cut_due(&mut self) -> bool {
        let declared = self.unnamed().len();
        let entries_max = self.state_entries_max;
        let Some(pieces) = self.pieces.as_mut() else { return false };
        pieces.cut_due()
            || pieces.writer().is_ok_and(|w| {
                w.state_entries().saturating_add(declared).saturating_add(PUTS_MARGIN).saturating_add(HEAD_ENTRIES) > entries_max
            })
    }

    /// Put a [Declared](eventfull_core::Declared) item for each track the chain holds that no block of it names: its
    /// definitions would be lost at the close else. Room made by
    /// the caller ([Self::close_cut_due]). A damaged block that holds a track's item loses that track: its reader
    /// reports the damage and lists no such track.
    pub(crate) fn declare(&mut self) -> Result<(), StoreError> {
        let unnamed = self.unnamed();
        for track in unnamed {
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
        let held = files.held_pieces().cloned();
        let done = pieces.close_as(reason)?;
        // closed is what is on the disk
        held.map_or(Ok(()), |h| h.wait_synced()).map_err(crate::error::fs_err)?;
        Ok(done.into_iter().map(|c| ClosedPiece { path: files.path_of(c.tape), piece: c.piece }).collect())
    }
}
