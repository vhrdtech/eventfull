//! Following a chain still being written, in place: [ChainReader::refresh].
//!
//! A reader opened on a chain whose last piece is unfinished keeps where that piece's good bytes end. A refresh
//! walks it on from there block by block, as a [RunFollower](crate::RunFollower) walks its piece, and takes what it
//! finds as an open would: chunk and summary blocks, definitions, records, live log items. A block cut by the end of
//! the file waits for the next refresh. Its [sources](PieceSources::rescan) are looked at again first: a piece
//! renamed once finished keeps its source, a new piece is read by its own index, as an open reads it. The kept
//! per-track caches (chunk directories with their leaf nodes, series timelines) are extended with the new chunks,
//! never built again from the whole run, so a refresh costs what was added, not what the run holds.
//!
//! What a refresh can't extend in place, it reads again whole, as [ChainReader::open] would, and says so
//! ([Refreshed::reopened]): a [ReadMode::Salvage] reader always; a source gone; a chain whose pieces no longer link
//! up in the order read; a block the walk can't place (a replaced copy, a piece head inside the piece); a bad block
//! in a piece that has since finished or been followed by another one; a chunk older than the newest of its track.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::index::IndexEntry;
use ww_tape::{Block, BlockKind, ByteSource, Cut, FileBlocks, FileError, TapeReader};

use super::{ChainReader, ChunkRef, LeafNode, PieceAt, PieceFound, ReadMode, SourceRead, chunk_ref, read_err, source_err};
use crate::describe::track_def_id;
use crate::error::StoreError;
use crate::read::{is_state_block, take_records, take_state};
use crate::sources::PieceSources;

/// The piece still being written, as a reader follows it: its place in [ChainReader::pieces] and the offset in its
/// source where its good bytes end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Walk {
    pos: usize,
    at: u64,
}

/// What a [ChainReader::refresh] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refreshed {
    /// Tracks whose chunks, summary blocks, records or live log items changed: a view lays these out again.
    pub tracks: BTreeSet<TrackId>,
    /// Whether the definitions or typed items changed: tracks, clocks or maps may be new.
    pub described: bool,
    /// Whether the chain was read again whole: every track counts as changed.
    pub reopened: bool,
}

impl Refreshed {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && !self.described && !self.reopened
    }
}

/// Chunk and summary blocks a refresh took, by track, in chain order: merged into the reader's lists at its end.
#[derive(Debug, Default)]
pub(super) struct Added {
    pub chunks: BTreeMap<u64, Vec<ChunkRef>>,
    pub summaries: BTreeMap<(u64, u8), Vec<ChunkRef>>,
}

/// How a walk of the piece being written ended.
enum Walked {
    /// At the end of its bytes now, or before a block that doesn't read whole (`bad` when the block's bytes are all
    /// there: no later write completes it).
    Waiting { bad: bool },
    /// Its tail read: the piece is finished.
    Finished,
    /// A block the walk can't place: the chain is read again whole.
    Unexpected,
}

impl<P: PieceSources> ChainReader<P> {
    /// The piece a [Self::refresh] walks on: the last of the chain when it is unfinished, the last of its source and its
    /// index read (`indexed`). None in [ReadMode::Salvage].
    pub(super) fn open_piece(&self, indexed: bool) -> Option<Walk> {
        if self.mode != ReadMode::Prefix || !indexed {
            return None;
        }
        let pos = self.pieces.len().checked_sub(1)?;
        let at = self.pieces.get(pos)?;
        let infos = self.infos.get(at.source)?;
        let info = infos.get(at.piece)?;
        (at.piece + 1 == infos.len() && info.tail.is_none()).then_some(Walk { pos, at: info.end })
    }

    /// Take piece `i` of [Self::pieces] by its index entries `found` (see [super::index_piece]); its chunk and summary
    /// blocks go to `added`.
    pub(super) fn index_found(&mut self, i: usize, found: &PieceFound, added: &mut Added) -> Result<(), StoreError> {
        let at = *self.pieces.get(i).expect("i is a piece of this reader");
        let info = self.infos.get(at.source).and_then(|p| p.get(at.piece)).expect("pieces name pieces of this reader");
        let src = self.sources.open(at.source)?;
        let into = super::Taken {
            described: &mut self.described,
            records: &mut self.records,
            log: &mut self.log,
            damage: &mut self.damage,
            lost_states: &mut self.lost_states,
        };
        let chunks = &mut added.chunks;
        super::index_piece(&*src, at.source, info, found, into, |e| {
            chunks.entry(e.track_id).or_default().push(chunk_ref(i, info.start, e))
        })?;
        for e in found.entries.iter().filter(|e| e.kind == BlockKind::Summary) {
            added.summaries.entry((e.track_id, e.level)).or_default().push(chunk_ref(i, info.start, e));
        }
        Ok(())
    }
}

impl<P: PieceSources + Clone> ChainReader<P> {
    /// Read what was added to the chain since it was opened or last refreshed, keeping what was read before: the new
    /// blocks of the piece being written, pieces renamed once finished, new pieces. The result is what a fresh
    /// [Self::open] of the same bytes reads; the cost is that of the bytes added, whatever the run holds before them.
    /// See the [module docs](self) for when it reads the chain again whole instead.
    pub fn refresh(&mut self) -> Result<Refreshed, StoreError> {
        if self.mode == ReadMode::Salvage {
            return self.reopen();
        }
        let rescanned = self.sources.rescan()?;
        if rescanned.gone {
            return self.reopen();
        }
        self.unsettle_last();
        let described = self.described.clone();
        let counts = self.record_counts();
        let mut added = Added::default();
        let mut rechain = self.infos.len() < self.sources.count();
        if let Some(w) = self.walk {
            match self.walk_on(w, &mut added)? {
                Walked::Waiting { bad: false } => {}
                // a bad block no later write completes: a fresh open reads past it once the piece is followed
                Walked::Waiting { bad: true } if !rechain && rescanned.moved.is_empty() => {}
                Walked::Waiting { bad: true } | Walked::Unexpected => return self.reopen(),
                Walked::Finished => {
                    if !self.find_again(w)? {
                        return self.reopen();
                    }
                    self.walk = None;
                    rechain = true;
                }
            }
        }
        if rechain && !self.add_sources(&mut added)? {
            return self.reopen();
        }
        let mut out = Refreshed { described: self.described != described, ..Refreshed::default() };
        self.forget_redefined(&described);
        self.merge(added, &mut out.tracks)?;
        self.changed_records(&counts, &mut out.tracks);
        Ok(out)
    }

    /// The chain read again whole from its sources, its verdicts kept where they were.
    fn reopen(&mut self) -> Result<Refreshed, StoreError> {
        let fresh = Self::open(self.sources.clone(), self.mode)?;
        *self = fresh.with_verdicts(Arc::clone(&self.verdicts), self.run, self.generation);
        let mut tracks: BTreeSet<TrackId> = self.chunks.keys().map(|id| TrackId(*id)).collect();
        tracks.extend(self.described.tracks.values().map(track_def_id));
        Ok(Refreshed { tracks, described: true, reopened: true })
    }

    /// Walk the piece being written on from `w`, taking each block as an open does, to the end of its bytes now.
    fn walk_on(&mut self, w: Walk, added: &mut Added) -> Result<Walked, StoreError> {
        let at = *self.pieces.get(w.pos).expect("the walk names a piece of this reader");
        let start = self
            .infos
            .get(at.source)
            .and_then(|p| p.get(at.piece))
            .expect("pieces name pieces of this reader")
            .start;
        let src = self.sources.open(at.source)?;
        let len = src.size().map_err(source_err)?;
        // a close record read: the piece is closed, its tail may not be written yet
        let mut close = None;
        let walked = if len <= w.at {
            Walked::Waiting { bad: false }
        } else {
            let rd = SourceRead { src: &*src, at: w.at, len };
            let mut blocks = FileBlocks::new(rd).starting_at(w.at);
            loop {
                // the block borrows the walk: its bytes are taken out before the walk says where it was
                let next = match blocks.next_block() {
                    None => break Walked::Waiting { bad: false },
                    Some(Ok(block)) => Ok(block.bytes().to_vec()),
                    Some(Err(e)) => Err(e),
                };
                let bytes = match next {
                    Ok(bytes) => bytes,
                    Err(FileError::Io(e)) => return Err(StoreError::Read(Box::new(e))),
                    Err(FileError::Cut { why: Cut::Truncated { .. }, .. }) => break Walked::Waiting { bad: false },
                    Err(FileError::Cut { .. }) => break Walked::Waiting { bad: true },
                    Err(_) => break Walked::Unexpected,
                };
                let offset = blocks.offset();
                let block = Block::read(&bytes).map_err(StoreError::Block)?;
                let piece_offset = offset - start;
                match block.kind {
                    BlockKind::PieceHead => break Walked::Unexpected,
                    BlockKind::Tail => break Walked::Finished,
                    BlockKind::Close => {
                        let read = ww_tape::piece::CloseBlock::read(&block).map(|c| (c.close(), c.tracks().collect::<Vec<_>>()));
                        close = Some((read, piece_offset));
                    }
                    BlockKind::Records if is_state_block(&block) => take_state(&mut self.described, &mut self.records, &block, true)?,
                    BlockKind::Records => take_records(&self.described, &mut self.records, &mut self.log, &block)?,
                    BlockKind::Events | BlockKind::Series => {
                        if let Some(e) = IndexEntry::of_block(piece_offset, &block) {
                            if e.kind == BlockKind::Events {
                                self.log.chunk(e.track_number, e.first_item, e.count);
                            }
                            added.chunks.entry(e.track_id).or_default().push(chunk_ref(w.pos, start, &e));
                        }
                    }
                    BlockKind::Summary => {
                        if let Some(e) = IndexEntry::of_block(piece_offset, &block) {
                            added.summaries.entry((e.track_id, e.level)).or_default().push(chunk_ref(w.pos, start, &e));
                        }
                    }
                    _ => {}
                }
                let end = offset + bytes.len() as u64;
                self.walk = Some(Walk { pos: w.pos, at: end });
            }
        };
        // the piece as an open finds it now: its good bytes end where the walk is
        let end = self.walk.map_or(w.at, |w| w.at);
        if let Some(p) = self.infos.get_mut(at.source).and_then(|p| p.get_mut(at.piece)) {
            p.end = end;
            p.cut = (end < len).then_some(end);
            match close {
                Some((Ok(f), offset)) => {
                    p.close = Some(f);
                    p.close_error = None;
                    p.close_offset = Some(offset);
                }
                Some((Err(e), _)) => p.close_error = Some(e),
                None => {}
            }
        }
        if let Some(l) = self.lens.get_mut(at.source) {
            *l = len;
        }
        Ok(walked)
    }

    /// Find the pieces of the walked piece's source again, now that its tail is written; false when they are not
    /// the pieces found before.
    fn find_again(&mut self, w: Walk) -> Result<bool, StoreError> {
        let at = *self.pieces.get(w.pos).expect("the walk names a piece of this reader");
        let src = self.sources.open(at.source)?;
        let t = TapeReader::open(&*src).map_err(read_err)?;
        let Some(old) = self.infos.get_mut(at.source) else {
            return Ok(false);
        };
        let same = t.pieces().len() == old.len() && t.pieces().iter().zip(old.iter()).all(|(a, b)| a.start == b.start);
        if same {
            *old = t.pieces().to_vec();
            if let Some(l) = self.lens.get_mut(at.source) {
                *l = t.len();
            }
        }
        Ok(same)
    }

    /// Leave the last source to be found again when it holds no piece with a head: a piece being started, its head not
    /// whole yet when it was looked at.
    fn unsettle_last(&mut self) {
        let Some(last) = self.infos.len().checked_sub(1) else { return };
        if self.infos.get(last).is_some_and(|p| p.iter().all(|p| p.summary().is_none())) && self.pieces.iter().all(|p| p.source != last) {
            self.infos.truncate(last);
            self.lens.truncate(last);
        }
    }

    /// Find the pieces of the sources not read yet, link the chain again and take its new pieces; false when the
    /// chain no longer starts with the pieces read before. A last source without a piece head yet (a piece being
    /// started) is left for the next refresh.
    fn add_sources(&mut self, added: &mut Added) -> Result<bool, StoreError> {
        let from = self.infos.len();
        // a source looked at before without a piece is found again
        self.unread.retain(|(s, _)| *s < from);
        let mut found = Vec::new();
        for i in from..self.sources.count() {
            let (infos, len, f) = match self.find(i) {
                Ok(f) => f,
                Err(e) => {
                    self.unread.push((i, e));
                    (Vec::new(), 0, Vec::new())
                }
            };
            self.infos.push(infos);
            self.lens.push(len);
            found.push(f);
        }
        let last = self.infos.len().checked_sub(1);
        if last.is_some_and(|l| l >= from && self.infos.get(l).is_none_or(|p| p.iter().all(|p| p.summary().is_none()))) {
            let l = last.expect("checked above");
            self.infos.truncate(l);
            self.lens.truncate(l);
            found.pop();
        }
        // another format or layout: an open refuses it
        let new = self.infos.get(from..).unwrap_or_default().iter().flatten();
        if new.clone().any(|p| p.version.is_some() || p.head_error.is_some() || p.close_error.is_some()) {
            return Ok(false);
        }
        let mut all: Vec<PieceAt> = Vec::new();
        let mut summaries = Vec::new();
        for (source, infos) in self.infos.iter().enumerate() {
            for (piece, p) in infos.iter().enumerate() {
                if let Some(s) = p.summary() {
                    summaries.push(s);
                    all.push(PieceAt { source, piece });
                }
            }
        }
        let report = ww_tape::piece::check_chain(&summaries);
        let order: Vec<PieceAt> = report.order.iter().filter_map(|&i| all.get(i).copied()).collect();
        let read = self.pieces.len();
        if order.get(..read) != Some(&self.pieces[..]) {
            return Ok(false);
        }
        self.report = report;
        self.pieces = order;
        let mut indexed = true;
        for i in read..self.pieces.len() {
            let at = *self.pieces.get(i).expect("i is below the count");
            // a new piece of a source read before: not one this reader can add
            let Some(f) = at.source.checked_sub(from).and_then(|s| found.get_mut(s)) else {
                return Ok(false);
            };
            match f.get_mut(at.piece).and_then(Option::take) {
                Some(f) => {
                    self.index_found(i, &f, added)?;
                    indexed = true;
                }
                None => {
                    self.lost_states.unknown = true;
                    indexed = false;
                }
            }
        }
        if self.pieces.len() > read {
            self.walk = self.open_piece(indexed);
        }
        Ok(true)
    }

    /// Records found of each track by number.
    fn record_counts(&self) -> (BTreeMap<u32, usize>, BTreeMap<u32, u64>) {
        let records = self.records.iter().map(|(n, r)| (*n, r.len())).collect();
        let log = self.described.tracks.keys().map(|n| (*n, self.log.changes(*n))).collect();
        (records, log)
    }

    /// Add to `tracks` those whose records or live log items changed since `before` ([Self::record_counts]).
    fn changed_records(&self, before: &(BTreeMap<u32, usize>, BTreeMap<u32, u64>), tracks: &mut BTreeSet<TrackId>) {
        let (records, log) = self.record_counts();
        for (n, r) in &records {
            if before.0.get(n) != Some(r)
                && let Some(def) = self.described.tracks.get(n)
            {
                tracks.insert(track_def_id(def));
            }
        }
        for (n, c) in &log {
            if before.1.get(n) != Some(c)
                && let Some(def) = self.described.tracks.get(n)
            {
                tracks.insert(track_def_id(def));
            }
        }
    }

    /// Drop the kept caches of the tracks whose definition changed since `before`: a directory or timeline is made
    /// for the track's kind.
    fn forget_redefined(&mut self, before: &crate::describe::Described) {
        if self.described.tracks == before.tracks {
            return;
        }
        let redefined: Vec<TrackId> = self
            .described
            .tracks
            .iter()
            .filter(|(n, d)| before.tracks.get(n) != Some(d))
            .map(|(_, d)| track_def_id(d))
            .collect();
        let dirs = self.directories.get_mut().expect("no panic holds the directories");
        let timelines = self.timelines.get_mut().expect("no panic holds the timelines");
        for id in redefined {
            dirs.remove(&id);
            timelines.remove(&id);
        }
    }

    /// Merge the blocks `added` into the reader's lists as an open sorts them, and extend the kept caches of each track
    /// with them; a track that got a chunk before its newest has its caches dropped, made again by the next read.
    fn merge(&mut self, added: Added, tracks: &mut BTreeSet<TrackId>) -> Result<(), StoreError> {
        // tracks whose chunks were all appended, with how many they had, and those whose order changed
        let mut appended: BTreeMap<TrackId, usize> = BTreeMap::new();
        let mut reordered = BTreeSet::new();
        for (id, new) in added.chunks {
            let list = self.chunks.entry(id).or_default();
            let old = list.len();
            let mut inside = false;
            for c in new {
                if list.last().is_none_or(|l| c.first_item > l.first_item) {
                    list.push(c);
                    continue;
                }
                // the same chunk found again: the first one stays
                if let Err(p) = list.binary_search_by_key(&c.first_item, |l| l.first_item) {
                    list.insert(p, c);
                    inside = true;
                }
            }
            if list.len() != old {
                tracks.insert(TrackId(id));
                match inside {
                    true => reordered.insert(TrackId(id)),
                    false => appended.insert(TrackId(id), old).is_none(),
                };
            }
        }
        // the item trees that grew: their directories take the new leaf nodes
        let mut trees = BTreeSet::new();
        for ((id, level), new) in added.summaries {
            let list = self.summaries.entry((id, level)).or_default();
            let mut changed = false;
            for c in new {
                // of one first item the block covering the most stays, the first found of those
                match list.binary_search_by_key(&c.first_item, |l| l.first_item) {
                    Ok(p) => {
                        if let Some(kept) = list.get_mut(p).filter(|k| k.count < c.count) {
                            *kept = c;
                            changed = true;
                        }
                    }
                    Err(p) => {
                        list.insert(p, c);
                        changed = true;
                    }
                }
            }
            if changed {
                tracks.insert(TrackId(id));
                if level == 0 {
                    trees.insert(TrackId(id));
                }
            }
        }
        {
            let dirs = self.directories.get_mut().expect("no panic holds the directories");
            let timelines = self.timelines.get_mut().expect("no panic holds the timelines");
            for id in &reordered {
                dirs.remove(id);
                timelines.remove(id);
            }
        }
        let grown = appended.keys().chain(&trees).filter(|t| !reordered.contains(*t)).copied().collect::<BTreeSet<_>>();
        for track in grown {
            self.extend_directory(track, appended.get(&track).copied())?;
        }
        Ok(())
    }

    /// Extend the kept directory of `track` with its chunks from `from` on (None: no new chunk), and its leaf nodes
    /// with those of the item tree past the last one kept when it holds nodes. A series timeline is extended by the
    /// next read that reaches past it.
    fn extend_directory(&mut self, track: TrackId, from: Option<usize>) -> Result<(), StoreError> {
        let Some((start, nodes)) = self
            .directories
            .get_mut()
            .expect("no panic holds the directories")
            .get(&track)
            .map(|(d, nodes)| (d.nodes_end(), *nodes))
        else {
            return Ok(());
        };
        // what the directory takes is read before it leaves the map, so no read in between makes another one
        let entries: Vec<_> = self
            .chunks(track)
            .get(from.unwrap_or(usize::MAX)..)
            .unwrap_or_default()
            .iter()
            .map(|c| self.entry(c))
            .collect();
        let end = self.chunks(track).last().map_or(0, ChunkRef::end_item);
        let leaves = match nodes && end > start {
            true => self.leaf_nodes_in(track, start..end),
            false => Vec::new(),
        };
        let dirs = self.directories.get_mut().expect("no panic holds the directories");
        let Some((d, _)) = dirs.remove(&track) else { return Ok(()) };
        // extended in place unless a read still holds it: a copy shares all but its last segments
        let mut d = Arc::try_unwrap(d).unwrap_or_else(|held| (*held).clone());
        for e in entries {
            d.push(e, None);
        }
        d.add_nodes(leaves);
        dirs.insert(track, (Arc::new(d), nodes));
        Ok(())
    }

    /// The level-0 nodes of events track `track`'s item tree starting in `items`, see [Self::leaf_nodes].
    fn leaf_nodes_in(&self, track: TrackId, items: std::ops::Range<u64>) -> Vec<LeafNode> {
        let start = items.start;
        self.leaf_nodes_of(track, items).into_iter().filter(|n| n.first_item >= start).collect()
    }
}
