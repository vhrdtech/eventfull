//! Following a chain still being written, in place: [ChainReader::refresh].
//!
//! A reader opened on a chain whose last piece is unfinished keeps where that piece's good bytes end. A refresh
//! walks it on from there block by block, as a [RunFollower](crate::RunFollower) walks its piece, and takes what it
//! finds as an open would: chunk and summary blocks, definitions, records, live log items. A block cut by the end of
//! the file waits for the next refresh. Its [sources](PieceSources::rescan) are looked at again first: a piece
//! renamed once finished keeps its source, a new piece is read by its own index, as an open reads it; so is a piece
//! after the tail of the last one in the same file, as a project file's chain cuts its pieces. The kept
//! per-track caches are extended with the new chunks (whole chunk directories, series timelines) or made again from
//! what they kept (a paged directory its groups of pages kept, an item tree's leaf nodes those kept), never built
//! again from the whole run, so a refresh costs what was added, not what the run holds.
//!
//! What a refresh can't extend in place, it reads again whole, as [ChainReader::open] would, and says so
//! ([Refreshed::reopened]): a [ReadMode::Salvage] reader always; a source gone; a chain whose pieces no longer link
//! up in the order read; a block the walk can't place (a replaced copy, a piece head inside the piece); a bad block
//! in a piece that has since finished or been followed by another one; a chunk older than the newest of its track;
//! a source cut back below what was read.
//!
//! A refresh takes what it found only at its end: one that fails returns the error and leaves the reader as it was,
//! and the next refresh reads the same bytes again. The pieces a chain kept in memory dropped are let go first, in
//! place, also when a reader fell behind its whole chain ([ChainReader::refresh]).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::index::IndexEntry;
use ww_tape::{Block, BlockKind, ByteSource, Cut, FLAG_WITH_NEXT, FileBlocks, FileError, TapeReader};

use super::held::Held;
use super::{ChainReader, ChunkRef, KeptPiece, PieceAt, PieceFound, ReadMode, SourceRead, chunk_ref, read_err, source_err};
use crate::describe::track_def_id;
use crate::error::StoreError;
use crate::files::away::whole;
use crate::read::{is_state_block, take_records, take_state};
use crate::sources::PieceSources;

/// A close block a walk read, and where in its piece.
type WalkedClose = (Result<(ww_tape::piece::Close, Vec<ww_tape::piece::TrackRange>), ww_tape::index::IndexError>, u64);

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
    /// Of [Self::tracks], those whose chunks and summary blocks only grew, each with the least first item of what was
    /// added: a read of the items before it gives what it gave before. A track changed otherwise is not here.
    pub grown: BTreeMap<TrackId, u64>,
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
    /// Events and series tracks' pages of closed pieces, their entries unread ([super::chunk_list])
    pub pages: BTreeMap<u64, Vec<super::chunk_list::PagedPiece>>,
    /// The piece a walk read to its tail, by its number in the reader, when its final index pages chunk tracks'
    /// lists: those the walk held of those tracks go, its pages in [Self::pages] take their place
    pub walked: Option<usize>,
    /// Grid tracks with new blocks: their kept index lists them on the next ask, and they count as changed (CORE-178)
    pub grids: BTreeMap<u64, super::grid::GridAdded>,
}

/// Pieces found after the last one of a source read before: a chain whose pieces follow each other in one file.
pub(super) struct Grown {
    source: usize,
    /// The number in its source of the first new piece
    from: usize,
    /// What pass one found of each new piece
    found: Vec<Option<super::PieceFound>>,
}

/// What looking at a source's pieces again found.
enum Again {
    /// The pieces read before, and no more
    Same,
    /// The pieces read before, then more
    Grown(Grown),
    /// Other pieces: the chain is read again whole
    Other,
}

/// What a refresh changes before it takes what it found, kept to put back when it fails.
pub(super) struct Saved {
    walk: Option<Walk>,
    /// What a walk changes of the walked piece, and its source's length: a few fields, never the piece's entries,
    /// whose copy would cost the piece's size
    walked: Option<WalkedPiece>,
    /// The pieces of a source and its length as they were, when the refresh found them again
    /// ([ChainReader::find_again])
    found_again: Option<(usize, Arc<Vec<KeptPiece>>, Option<u64>)>,
    infos_end: usize,
    lens_end: usize,
    pieces_end: usize,
    marks_end: usize,
    /// Kept when the refresh links the chain again
    report: Option<ww_tape::piece::ChainReport>,
    described: Arc<super::Described>,
    definitions: Option<Arc<[ww_tape::ItemHash]>>,
    /// Records found of each track, live log changes and puts of each state track ([ChainReader::record_counts])
    counts: Counts,
    log: crate::livelog::LogReader,
    damage_len: usize,
    stretches_len: usize,
    /// Whether the chain had state records not known at all
    unknown: bool,
}

/// Records found of each track, live log changes, and puts of each state track, by track number.
type Counts = (BTreeMap<u32, usize>, BTreeMap<u32, u64>, BTreeMap<u32, (usize, usize)>);

/// The fields of the piece being written that a walk changes, as they were.
struct WalkedPiece {
    source: usize,
    piece: usize,
    len: Option<u64>,
    end: u64,
    cut: Option<u64>,
    close: Option<(ww_tape::piece::Close, Vec<ww_tape::piece::TrackRange>)>,
    close_error: Option<ww_tape::index::IndexError>,
    summary: Option<ww_tape::piece::PieceSummary>,
    close_offset: Option<u64>,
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
        let (pos, at) = self.pieces.last()?;
        let infos = self.infos.get(at.source)?;
        let info = infos.get(at.piece)?;
        (at.piece + 1 == infos.len() && info.tail.is_none()).then_some(Walk { pos, at: info.end })
    }

    /// Where the walk of piece `pos` of [Self::pieces] is in its source: the blocks before it are those the reader
    /// took. None for a piece not walked.
    pub(super) fn walk_end(&self, pos: usize) -> Option<u64> {
        self.walk.filter(|w| w.pos == pos).map(|w| w.at)
    }

    /// Take piece `i` of [Self::pieces] by its index entries `found` (see [super::index_piece]); its chunk and summary
    /// blocks go to `added`.
    pub(super) fn index_found(&mut self, i: usize, found: &PieceFound, added: &mut Added) -> Result<(), StoreError> {
        let at = *self.pieces.get(i).expect("i is a piece of this reader");
        let info = self.infos.get(at.source).and_then(|p| p.get(at.piece)).expect("pieces name pieces of this reader");
        let src = self.sources.open(at.source)?;
        self.work.indexed(found.listed());
        let into = super::Taken {
            described: Arc::make_mut(&mut self.described),
            records: &mut self.records,
            entries: &mut self.entry_order,
            log: &mut self.log,
            damage: &mut self.damage,
            stretches: &mut self.stretches,
            puts: (&mut self.puts, i),
            known: &self.definitions,
        };
        let chunks = &mut added.chunks;
        self.definitions = super::index_piece(&*src, at.source, info, found, into, |e| {
            chunks.entry(e.track_id.get()).or_default().push(chunk_ref(i, info.start, e));
        })?;
        for e in found.entries.iter().filter(|e| e.kind == BlockKind::Summary && self.described.reads(e.number)) {
            added.summaries.entry((e.track_id.get(), e.level)).or_default().push(chunk_ref(i, info.start, e));
        }
        for e in found.entries.iter().filter(|e| self.described.reads_grid(e.number)) {
            let block = super::grid::GridBlock { piece: i, start: info.start, entry: *e, head: None };
            added.grids.entry(e.track_id.get()).or_default().blocks.push(block);
        }
        let grid = |id: u64| self.described.track_by_id(TrackId(id)).is_some_and(crate::describe::is_grid);
        let shared = self.described.track_ids().filter(|id| found.pages.shared.contains_key(id));
        for id in found.pages.pages.iter().map(|p| p.track_id.get()).chain(shared).filter(|id| grid(*id)) {
            added.grids.entry(id).or_default().pieces.insert(i);
        }
        self.page_found(i, found, added, true)
    }

    /// Page the chunk tracks' lists of piece `i` of [Self::pieces] by the pages `found` names into `added`, as an
    /// open pages a closed piece's. With `log`, the live log takes the chunks of the events pages that may change it,
    /// after the piece's records: each drops items logged before its place, so the log ends as it would taking each
    /// chunk in file order. Those pages are read: a page of a project file holds other owners' chunks too.
    fn page_found(&mut self, i: usize, found: &PieceFound, added: &mut Added, log: bool) -> Result<(), StoreError> {
        let at = *self.pieces.get(i).expect("i is a piece of this reader");
        let start = self
            .infos
            .get(at.source)
            .and_then(|p| p.get(at.piece))
            .expect("pieces name pieces of this reader")
            .start;
        let mut by_track: BTreeMap<u64, Vec<ww_tape::IndexPage>> = BTreeMap::new();
        for page in &found.pages.pages {
            by_track.entry(page.track_id.get()).or_default().push(*page);
        }
        let own = by_track.into_iter().map(|(id, pages)| {
            let stretches = found.pages.stretches.get(&id).cloned();
            (id, std::borrow::Cow::Owned(super::chunk_list::TrackPages::of(pages, stretches)))
        });
        let mut lists: BTreeMap<u64, std::borrow::Cow<'_, super::chunk_list::TrackPages>> = own.collect();
        for id in self.described.track_ids() {
            if let Some(pages) = found.pages.shared.get(&id) {
                lists.entry(id).or_insert(std::borrow::Cow::Borrowed(pages));
            }
        }
        for (id, list) in lists {
            // the numbers the definitions in force at the piece's end give the id, as its entries are taken above
            let (mut numbers, lineage) = self.described.numbers_of(eventfull_core::TrackId(id));
            if numbers.is_empty() && !lineage {
                continue;
            }
            numbers.shrink_to_fit();
            let is_logged = log && numbers.iter().any(|n| self.log.knows(*n));
            let asked = list.chunks.iter().enumerate().filter(|(_, p)| is_logged && p.key.kind == BlockKind::Events);
            let logged: Vec<usize> = asked
                .filter(|(_, p)| numbers.iter().any(|n| self.log.takes_chunk(*n, p.row.end_item.get())))
                .map(|(k, _)| k)
                .collect();
            let levels = list.levels.iter().map(|(level, pages)| (*level, super::chunk_list::LevelPages::unread(pages)));
            let mut piece = super::chunk_list::PagedPiece {
                piece: i,
                source: at.source,
                start,
                numbers,
                lineage,
                pages: Arc::clone(&list.chunks),
                stretches: None,
                summaries: levels.collect(),
            };
            // the stretches the piece states of the id are this reader's where its chunks all go by a number it takes
            let stated = list.stretches.as_ref().filter(|s| piece.takes(s.number));
            piece.stretches = stated.and_then(|s| s.rows.clone());
            if !logged.is_empty() {
                self.log_pages(&piece, &logged)?;
            }
            added.pages.entry(id).or_default().push(piece);
        }
        Ok(())
    }

    /// The live log takes the chunks of pages `logged` of `pp`. A page that doesn't read is damage, and the log takes
    /// its whole item range for each of the track's numbers: it may have sealed any of them.
    fn log_pages(&mut self, pp: &super::chunk_list::PagedPiece, logged: &[usize]) -> Result<(), StoreError> {
        let src = self.sources.open(pp.source)?;
        for &k in logged {
            match self.read_page(&src, pp, k)? {
                Ok(entries) => {
                    for e in entries.iter().filter(|e| e.kind == BlockKind::Events && pp.takes(e.number)) {
                        self.log.chunk_at(e.number, (e.first_item.get(), e.count), e.offset);
                    }
                }
                Err(d) => {
                    self.page_failed(d);
                    let row = pp.pages.get(k).expect("logged names pages of pp").row;
                    let (first, end) = (row.first_item.get(), row.end_item.get());
                    for n in &pp.numbers {
                        self.log.chunk(*n, first, end.saturating_sub(first));
                    }
                }
            }
        }
        Ok(())
    }
}

impl<P: PieceSources + Clone> ChainReader<P> {
    /// Read what was added to the chain since it was opened or last refreshed, keeping what was read before: the new
    /// blocks of the piece being written, pieces renamed once finished, new pieces. The result is what a fresh
    /// [Self::open] of the same bytes reads; the cost is that of the bytes added, whatever the run holds before them.
    /// It reads the chain again whole instead, and says so ([Refreshed::reopened]), when it can't go on in place: a
    /// [ReadMode::Salvage] reader, a source gone or cut back, pieces no longer linking up, a block it can't place.
    ///
    /// A refresh takes what it found only at its end: one that returns an error leaves the reader as it was before it,
    /// but for the pieces it dropped, and the next refresh reads the same bytes again. The tracks of a drop are
    /// reported by the next refresh that returns.
    pub fn refresh(&mut self) -> Result<Refreshed, StoreError> {
        let _hushed = self.marks().hush();
        // the open frames were of the chain as it was: newer chunks hold them now
        self.drop_open();
        // summary blocks come and go with pieces: summed again on the next ask; a sum a panic left is let go too
        self.summary_bytes.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        if self.mode == ReadMode::Salvage {
            return self.reopen();
        }
        // a piece between those read: what is made of them is made again in order
        if self.sources.rescan()?.came_between > 0 {
            return self.reopen();
        }
        let mut out = Refreshed::default();
        let mut unreported = std::mem::take(&mut self.unreported);
        let pieces = self.pieces.first();
        let dropped =
            (self.sources.first() <= self.infos.first() || self.drop_front(&mut unreported)) && self.drop_between(&mut unreported);
        self.unreported = unreported;
        // a grid index lets go of the blocks of the pieces dropped on its next ask
        if self.pieces.first() != pieces {
            self.grids_added(BTreeMap::new(), true);
        }
        if !dropped {
            return self.reopen();
        }
        self.unsettle_last();
        let mut saved = self.save();
        let mut added = Added::default();
        // blocks passed over because they are away would be passed over for good
        let taken = whole(|| self.take_new(&mut saved, &mut added));
        if !matches!(taken, Ok(true)) {
            let reopened = match taken {
                Ok(_) => self.reopen(),
                Err(e) => Err(e),
            };
            if reopened.is_err() {
                self.restore(saved);
            }
            return reopened;
        }
        // a writer of a newer wire took the file on: what it added is not read
        if let Some(refused) = self.described.refused() {
            self.restore(saved);
            return Err(StoreError::Refused(refused));
        }
        out.described = self.described != saved.described;
        self.forget_redefined(&saved.described);
        let grids = std::mem::take(&mut added.grids);
        out.tracks.extend(grids.keys().copied().map(TrackId));
        self.grids_added(grids, false);
        out.grown = self.merge(added, &mut out.tracks);
        // the merge extended the lists of the tracks that grew
        for track in out.tracks.iter().filter(|t| !out.grown.contains_key(*t)) {
            self.chunks_changed(*track);
        }
        let grown = std::mem::take(&mut out.grown);
        let mut moved = BTreeSet::new();
        self.changed_records(&saved.counts, &mut moved);
        moved.extend(self.unreported.iter().copied());
        out.grown = grown.into_iter().filter(|(t, _)| !moved.contains(t)).collect();
        out.tracks.append(&mut moved);
        out.tracks.append(&mut self.unreported);
        Ok(out)
    }

    /// What a refresh changes before it takes what it found: put back by [Self::restore] when it fails.
    fn save(&self) -> Saved {
        let walked = self.walk.and_then(|w| {
            let at = *self.pieces.get(w.pos)?;
            let p = self.infos.get(at.source)?.get(at.piece)?;
            Some(WalkedPiece {
                source: at.source,
                piece: at.piece,
                len: self.lens.get(at.source).copied(),
                end: p.end,
                cut: p.cut,
                close: p.close.clone(),
                close_error: p.close_error,
                close_offset: p.close_offset,
                summary: p.summary.clone(),
            })
        });
        Saved {
            walk: self.walk,
            walked,
            found_again: None,
            infos_end: self.infos.end(),
            lens_end: self.lens.end(),
            pieces_end: self.pieces.end(),
            marks_end: self.record_marks.end(),
            report: None,
            described: Arc::clone(&self.described),
            definitions: None,
            counts: self.record_counts(),
            log: self.log.clone(),
            damage_len: self.damage.len(),
            stretches_len: self.stretches.len(),
            unknown: self.puts.unknown,
        }
    }

    /// Put back what [Self::save] kept: the reader as it was before the refresh began.
    fn restore(&mut self, saved: Saved) {
        self.walk = saved.walk;
        self.infos.truncate(saved.infos_end);
        self.lens.truncate(saved.lens_end);
        if let Some((source, infos, len)) = saved.found_again {
            if let Some(p) = self.infos.get_mut(source) {
                *p = infos;
            }
            if let (Some(l), Some(len)) = (self.lens.get_mut(source), len) {
                *l = len;
            }
        }
        if let Some(w) = saved.walked {
            if let Some(p) = self.infos.get_mut(w.source).and_then(|p| Arc::make_mut(p).get_mut(w.piece)) {
                p.summary = w.summary;
                let p = &mut p.info;
                p.end = w.end;
                p.cut = w.cut;
                p.close = w.close;
                p.close_error = w.close_error;
                p.close_offset = w.close_offset;
            }
            if let (Some(l), Some(len)) = (self.lens.get_mut(w.source), w.len) {
                *l = len;
            }
        }
        self.pieces.truncate(saved.pieces_end);
        self.record_marks.truncate(saved.marks_end);
        if let Some(report) = saved.report {
            self.report = report;
        }
        self.described = saved.described;
        if let Some(definitions) = saved.definitions {
            self.definitions = definitions;
        }
        let (lens, _, puts) = saved.counts;
        self.puts.truncate(&puts);
        self.puts.unknown = saved.unknown;
        self.records.retain(|n, r| match lens.get(n) {
            Some(len) => {
                r.truncate(*len);
                true
            }
            None => false,
        });
        self.records_changed();
        self.log = saved.log;
        self.damage.truncate(saved.damage_len);
        self.stretches.truncate(saved.stretches_len);
    }

    /// Read what was added since the last refresh into `added` and the reader's records, definitions and pieces;
    /// false when the chain must be read again whole.
    fn take_new(&mut self, saved: &mut Saved, added: &mut Added) -> Result<bool, StoreError> {
        let mut rechain = self.infos.end() < self.sources.count();
        let mut grown = None;
        if self.walk.is_none()
            && !rechain
            && let Some(source) = self.grew_after_last()?
        {
            // the last piece finished before, its file written on: the chain's next pieces follow in it
            match self.find_again(source, saved, (true, None))?.0 {
                Again::Same => {}
                Again::Grown(g) => {
                    grown = Some(g);
                    rechain = true;
                }
                Again::Other => return Ok(false),
            }
        }
        if let Some(w) = self.walk {
            // a piece followed by another is likely finished: the walk stops where its final index starts
            let bound = if rechain { self.final_index_at(w)? } else { None };
            match self.walk_on(w, bound, added)? {
                Walked::Waiting { bad: false } => {}
                // a bad block no later write completes: a fresh open reads past it once the piece is followed
                Walked::Waiting { bad: true } if !rechain => {}
                Walked::Waiting { bad: true } | Walked::Unexpected => return Ok(false),
                Walked::Finished => {
                    let at = *self.pieces.get(w.pos).expect("the walk names a piece of this reader");
                    let (again, finished) = self.find_again(at.source, saved, (false, Some(at.piece)))?;
                    match again {
                        Again::Same => {}
                        Again::Grown(g) => grown = Some(g),
                        Again::Other => return Ok(false),
                    }
                    // its final index pages the chunk tracks' lists, as an open of the finished piece pages them
                    if let Some(f) = finished.filter(|f| f.pages.has_chunks()) {
                        // the walk gave the live log each chunk
                        self.page_found(w.pos, &f, added, false)?;
                        added.walked = Some(w.pos);
                    }
                    self.walk = None;
                    rechain = true;
                }
            }
        }
        if rechain {
            saved.report = Some(self.report.clone());
            saved.definitions = Some(self.definitions.clone());
            return self.add_sources(added, grown);
        }
        Ok(true)
    }

    /// The source of the chain's last piece when that piece is finished and the source is longer than read: a chain
    /// whose pieces follow each other in one file goes on there.
    fn grew_after_last(&self) -> Result<Option<usize>, StoreError> {
        let Some((_, at)) = self.pieces.last() else { return Ok(None) };
        let finished = self.infos.get(at.source).and_then(|p| p.get(at.piece)).is_some_and(|p| p.tail.is_some());
        let Some(&read) = self.lens.get(at.source).filter(|_| finished) else {
            return Ok(None);
        };
        let len = self.sources.open(at.source)?.size().map_err(source_err)?;
        Ok((len > read).then_some(at.source))
    }

    /// The chain read again whole from its sources, its verdicts kept where they were.
    fn reopen(&mut self) -> Result<Refreshed, StoreError> {
        let mut fresh = Self::open_as(self.sources.clone(), self.mode, self.described.owner())?.with_verdicts(
            Arc::clone(&self.verdicts),
            self.run,
            self.generation,
        );
        fresh.cache = self.cache.take();
        fresh.work = std::mem::take(&mut self.work);
        fresh.set_index_pages_bytes_max(self.index_pages_bytes_max());
        *self = fresh;
        let mut tracks: BTreeSet<TrackId> = self.listed_track_ids().into_iter().map(TrackId).collect();
        tracks.extend(self.described.tracks.values().map(track_def_id));
        Ok(Refreshed { tracks, described: true, reopened: true, grown: BTreeMap::new() })
    }

    /// Where the final index of the piece `w` walks starts in its source, when the piece is finished and the walk is
    /// not past it: no data block comes after it, and it lists every block of the piece, which the walk took already.
    fn final_index_at(&self, w: Walk) -> Result<Option<u64>, StoreError> {
        let at = *self.pieces.get(w.pos).expect("the walk names a piece of this reader");
        let src = self.sources.open(at.source)?;
        let t = TapeReader::open(&*src).map_err(read_err)?;
        let Some(p) = t.pieces().get(at.piece) else { return Ok(None) };
        let index = p.tail.and(p.close.as_ref()).and_then(|(c, _)| c.final_index);
        Ok(index.map(|o| p.start + o).filter(|o| *o >= w.at))
    }

    /// Take block `bytes` at `offset` of the piece being walked (`pos` in the reader, starting at `start`) as an open
    /// does: its records, its chunk or summary entry into `added`, a close into `close`.
    fn take_walked(
        &mut self,
        bytes: &[u8],
        offset: u64,
        (pos, start): (usize, u64),
        close: &mut Option<WalkedClose>,
        added: &mut Added,
    ) -> Result<(), StoreError> {
        let block = Block::read(bytes).map_err(StoreError::Block)?;
        let piece_offset = offset - start;
        match block.kind {
            BlockKind::Close => {
                let read = ww_tape::piece::CloseBlock::read(&block).map(|c| (c.close(), c.tracks().collect::<Vec<_>>()));
                *close = Some((read, piece_offset));
            }
            BlockKind::Records | BlockKind::KeyedPuts if is_state_block(&block) => {
                take_state(Arc::make_mut(&mut self.described), (&mut self.puts, pos), &block, true)?;
            }
            BlockKind::CodedRecords => {
                let source = self.pieces.get(pos).map_or(0, |p| p.source);
                self.damage.push(super::Damage::new(source, offset, bytes.len() as u64));
            }
            BlockKind::Records => take_records(&self.described, (&mut self.records, &mut self.entry_order), &mut self.log, &block)?,
            BlockKind::Events | BlockKind::Series | BlockKind::TileSummary
                if let Some(e) = IndexEntry::of_block(piece_offset, &block).filter(|e| self.described.reads_grid(e.number)) =>
            {
                let head = block.chunk().map(|c| (c.head().tile, c.head().grid));
                let block = super::grid::GridBlock { piece: pos, start, entry: e, head };
                added.grids.entry(e.track_id.get()).or_default().blocks.push(block);
            }
            BlockKind::Events | BlockKind::Series | BlockKind::Levels => {
                // a grid's overview chunks (level above 0) are not the track's items
                if let Some(e) =
                    IndexEntry::of_block(piece_offset, &block).filter(|e| e.level == 0 && self.described.lists_chunks(e.number))
                {
                    if e.kind == BlockKind::Events {
                        self.log.chunk(e.number, e.first_item.get(), e.count);
                    }
                    added.chunks.entry(e.track_id.get()).or_default().push(chunk_ref(pos, start, &e));
                }
            }
            BlockKind::Summary => {
                if let Some(e) = IndexEntry::of_block(piece_offset, &block).filter(|e| self.described.reads(e.number)) {
                    added.summaries.entry((e.track_id.get(), e.level)).or_default().push(chunk_ref(pos, start, &e));
                }
            }
            // what the writer keeps of a piece itself
            BlockKind::TileSummary
            | BlockKind::KeyedPuts
            | BlockKind::Parity
            | BlockKind::Index
            | BlockKind::Tail
            | BlockKind::PieceHead
            | BlockKind::AppendHead
            | BlockKind::CloseSummary
            | BlockKind::Other(_) => {}
        }
        Ok(())
    }

    /// Walk the piece being written on from `w`, taking each block as an open does, to the end of its bytes now or to
    /// `bound`, where its final index starts ([Self::final_index_at]): there the piece is finished.
    fn walk_on(&mut self, w: Walk, bound: Option<u64>, added: &mut Added) -> Result<Walked, StoreError> {
        let at = *self.pieces.get(w.pos).expect("the walk names a piece of this reader");
        let start = self
            .infos
            .get(at.source)
            .and_then(|p| p.get(at.piece))
            .expect("pieces name pieces of this reader")
            .start;
        let src = self.sources.open(at.source)?;
        let len = src.size().map_err(source_err)?;
        // cut back below what was read: the chain is read again whole
        if len < w.at {
            return Ok(Walked::Unexpected);
        }
        let stop = bound.map_or(len, |b| b.min(len));
        // a close record read: the piece is closed, its tail may not be written yet
        let mut close = None;
        let walked = if stop <= w.at {
            Walked::Waiting { bad: false }
        } else {
            let rd = SourceRead { src: &*src, at: w.at, len: stop };
            let mut blocks = FileBlocks::new(rd).starting_at(w.at);
            // blocks of a run marked to go on with the next block: taken once the run is whole, as a scan lists it
            // (ww_tape's reader::runs); a run the end of the bytes tears waits, the walk before it
            let mut run: Vec<(Vec<u8>, u64)> = Vec::new();
            loop {
                // the block borrows the walk: its bytes are taken out before the walk says where it was
                let next = match blocks.next_block() {
                    None => break Walked::Waiting { bad: false },
                    Some(Ok(block)) => Ok(block.bytes().to_vec()),
                    Some(Err(e)) => Err(e),
                };
                let bytes = match next {
                    Ok(bytes) => bytes,
                    Err(FileError::Io(e)) => return Err(StoreError::read(e)),
                    Err(FileError::Cut { why: Cut::Truncated { .. }, .. }) => break Walked::Waiting { bad: false },
                    Err(FileError::Cut { .. }) => break Walked::Waiting { bad: true },
                    Err(_) => break Walked::Unexpected,
                };
                let offset = blocks.offset();
                let block = Block::read(&bytes).map_err(StoreError::Block)?;
                match block.kind {
                    BlockKind::PieceHead => break Walked::Unexpected,
                    BlockKind::Tail => break Walked::Finished,
                    BlockKind::Close => {}
                    _ if block.flags & FLAG_WITH_NEXT != 0 => {
                        run.push((bytes, offset));
                        continue;
                    }
                    _ => {}
                }
                for (bytes, offset) in run.drain(..).chain([(bytes, offset)]) {
                    self.take_walked(&bytes, offset, (w.pos, start), &mut close, added)?;
                    self.walk = Some(Walk { pos: w.pos, at: offset + bytes.len() as u64 });
                }
            }
        };
        // the piece as an open finds it now: its good bytes end where the walk is
        let end = self.walk.map_or(w.at, |w| w.at);
        let walked = match walked {
            Walked::Waiting { bad: false } if bound == Some(end) => Walked::Finished,
            walked => walked,
        };
        if let Some(p) = self.infos.get_mut(at.source).and_then(|p| Arc::make_mut(p).get_mut(at.piece)) {
            let KeptPiece { info: p, summary } = p;
            p.end = end;
            p.cut = (end < len).then_some(end);
            match close {
                Some((Ok(f), offset)) => {
                    p.close = Some(f);
                    p.close_error = None;
                    p.close_offset = Some(offset);
                    // the chain links by the close read, the piece unclosed until its tail is
                    if let (Some(s), Some((c, _))) = (summary, &p.close) {
                        s.end = Some((c.reason, c.hash, c.next));
                        s.unclosed = !p.is_closed();
                    }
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

    /// Find the pieces of `source` again, now that its last piece's tail is written or more was written after it:
    /// the pieces found before, more pieces after them, or other pieces. `finished`: the last piece was read finished,
    /// so a tail moved, or blocks of the piece past it, mean its writer resumed it. `walked`: the number in the source
    /// of the piece a walk read to its tail, whose final index is read with its chunk tracks' lists paged.
    fn find_again(
        &mut self,
        source: usize,
        saved: &mut Saved,
        (finished, walked): (bool, Option<usize>),
    ) -> Result<(Again, Option<PieceFound>), StoreError> {
        let src = self.sources.open(source)?;
        let mut t = TapeReader::open(&*src).map_err(read_err)?;
        let Some(old) = self.infos.get(source) else {
            return Ok((Again::Other, None));
        };
        let same = t.pieces().len() >= old.len() && t.pieces().iter().zip(old.iter()).all(|(a, b)| a.start == b.start);
        // a piece read finished and written on again (a project file's writer resumes its closed last piece): its
        // index and close are not those read
        let resumed = finished
            && old
                .last()
                .zip(t.pieces().get(old.len().wrapping_sub(1)))
                .is_some_and(|(a, b)| a.tail.is_some_and(|t| a.tail != b.tail || b.end > a.start + t.piece_len));
        if !same || resumed {
            return Ok((Again::Other, None));
        }
        // a piece found before whose head was not whole yet is not in the chain: it counts as new
        let from = self.pieces.iter().filter(|p| p.source == source).map(|p| p.piece + 1).max().unwrap_or(0);
        let mut found = Vec::new();
        let mut passed = super::PassedOver { damage: &mut self.damage, stretches: &mut self.stretches };
        if t.pieces().len() > from {
            // only the new pieces' indexes are read: those before were taken
            for piece in from..t.pieces().len() {
                found.push(super::piece_found(
                    &mut t,
                    (piece, source),
                    true,
                    &super::not_ahead,
                    (&mut self.known, &mut passed),
                )?);
            }
        }
        let len = self.lens.get(source).copied();
        let kept = super::kept_pieces(&t)?;
        let old = std::mem::replace(self.infos.get_mut(source).expect("looked at above"), kept);
        if saved.found_again.is_none() {
            saved.found_again = Some((source, old, len));
        }
        if let Some(l) = self.lens.get_mut(source) {
            *l = t.len();
        }
        let walked = match walked {
            Some(piece) => {
                let mut passed = super::PassedOver { damage: &mut self.damage, stretches: &mut self.stretches };
                super::piece_found(&mut t, (piece, source), true, &super::not_ahead, (&mut self.known, &mut passed))?
            }
            None => None,
        };
        let again = if found.is_empty() {
            Again::Same
        } else {
            Again::Grown(Grown { source, from, found })
        };
        Ok((again, walked))
    }

    /// Leave the last source to be found again when it holds no piece with a head: a piece being started, its head not
    /// whole yet when it was looked at.
    fn unsettle_last(&mut self) {
        let Some((last, infos)) = self.infos.last() else { return };
        if infos.iter().all(|p| p.summary.is_none()) && self.pieces.iter().all(|p| p.source != last) {
            self.infos.truncate(last);
            self.lens.truncate(last);
        }
    }

    /// Find the pieces of the sources not read yet, link the chain again and take its new pieces; false when the
    /// chain no longer starts with the pieces read before. A last source without a piece head yet (a piece being
    /// started) is left for the next refresh.
    fn add_sources(&mut self, added: &mut Added, mut grown: Option<Grown>) -> Result<bool, StoreError> {
        let from = self.infos.end();
        let mut found = super::Numbered::starting_at(from);
        // a source that doesn't open fails the refresh: the next one looks at it again
        for i in self.sources.held().into_iter().flatten().filter(|i| *i >= from) {
            // a series track's entries of a closed piece stay on disk, paged as an open pages them
            let (infos, len, f) = self.find(i, true, None)?;
            self.infos.push_at(i, infos);
            self.lens.push_at(i, len);
            found.push_at(i, f);
        }
        let last = self.infos.last().map(|(l, _)| l);
        if last.is_some_and(|l| l >= from && self.infos.get(l).is_none_or(|p| p.iter().all(|p| p.summary.is_none()))) {
            let l = last.expect("checked above");
            self.infos.truncate(l);
            self.lens.truncate(l);
            found.truncate(l);
        }
        // another format or layout: an open refuses it
        let refused = |p: &KeptPiece| p.version.is_some() || p.head_read().is_some_and(|h| h.error.is_some()) || p.close_error.is_some();
        if self.infos.numbered().filter(|(s, _)| *s >= from).flat_map(|(_, p)| p.iter()).any(refused) {
            return Ok(false);
        }
        if let Some(g) = &grown
            && self.infos.get(g.source).and_then(|p| p.get(g.from..)).is_some_and(|p| p.iter().any(refused))
        {
            return Ok(false);
        }
        let (report, order) = self.link();
        let read = self.pieces.len();
        if order.get(..read) != Some(self.pieces.as_slice()) {
            return Ok(false);
        }
        let pieces = self.number(order);
        // the pieces read keep their numbers
        if pieces.numbers().get(..read) != Some(self.pieces.numbers()) {
            return Ok(false);
        }
        self.report = report;
        self.pieces = pieces;
        let mut indexed = true;
        let new: Vec<(usize, PieceAt)> = self.pieces.numbered().skip(read).map(|(i, at)| (i, *at)).collect();
        for (i, at) in new {
            self.mark_records(i);
            // a new piece of a source read before: one after its last piece read, or not one this reader can add
            let f = match grown.as_mut().filter(|g| g.source == at.source) {
                Some(g) => at.piece.checked_sub(g.from).and_then(|k| g.found.get_mut(k)),
                None => found.get_mut(at.source).and_then(|f| f.get_mut(at.piece)),
            };
            let Some(f) = f else {
                return Ok(false);
            };
            if let Some(f) = f.take() {
                self.index_found(i, &f, added)?;
                indexed = true;
            } else {
                self.puts.unknown = true;
                indexed = false;
            }
        }
        if self.pieces.len() > read {
            self.walk = self.open_piece(indexed);
        }
        // a source looked at before without a piece was found again
        self.unread.retain(|(s, _)| *s < from);
        Ok(true)
    }

    /// The pieces of the sources held linked up as an open links them: how, and the pieces in chain order.
    fn link(&self) -> (ww_tape::piece::ChainReport, Vec<PieceAt>) {
        let mut all: Vec<PieceAt> = Vec::new();
        let mut summaries = Vec::new();
        for (source, infos) in self.infos.numbered() {
            for (piece, p) in infos.iter().enumerate() {
                if let Some(s) = p.summary.clone() {
                    summaries.push(s);
                    all.push(PieceAt { source, piece });
                }
            }
        }
        let report = ww_tape::piece::check_chain(&summaries);
        let order = report.order.iter().filter_map(|&i| all.get(i).copied()).collect();
        (report, order)
    }

    /// Drop what the reader holds of the sources dropped below [PieceSources::first], in place: the pieces before
    /// the first one held and everything read of them, as an open of the sources held reads them. The tracks that
    /// lost chunks, summary blocks or records go to `tracks`. A drop costs the pieces and tracks held and the
    /// segments of their lists dropped, never the chunks held. A reader behind its whole chain drops all it read. False
    /// when the reader can't drop them in place and reads the chain again whole: a dropped source that held no piece or a piece out of
    /// chain order, so the pieces held would be numbered otherwise by an open; live log records, whose open items a
    /// dropped piece may hold the start of; state records lost; the pieces held no longer linking up.
    fn drop_front(&mut self, tracks: &mut BTreeSet<TrackId>) -> bool {
        let first = self.sources.first();
        let dropped = self.pieces.iter().take_while(|p| p.source < first).count();
        // every piece read dropped: the pieces held are numbered from the first source held, as an open numbers them
        let piece = self.pieces.numbers().get(dropped).copied().unwrap_or(first);
        if piece != first || self.pieces.iter().skip(dropped).any(|p| p.source < first) || !self.log.is_empty() || self.states_lost() {
            return false;
        }
        self.infos.drop_before(first);
        self.lens.drop_before(first);
        let (report, order) = self.link();
        if order.as_slice() != self.pieces.as_slice().get(dropped..).unwrap_or_default() {
            return false;
        }
        self.report = report;
        self.pieces.drop_before(piece);
        if self.walk.is_some_and(|w| w.pos < piece) {
            self.walk = None;
        }
        self.unread.retain(|(s, _)| *s >= first);
        self.damage.retain(|d| d.source >= first);
        self.stretches.retain(|s| s.at.source >= first);
        self.attributed.retain(|(s, _)| *s >= first);
        self.drop_records(piece, tracks);
        // each track's chunks are in chain order: those of the dropped pieces come first
        let mut lost: BTreeMap<TrackId, usize> = BTreeMap::new();
        // the end of the items of each track's chunks dropped
        let mut lost_end: BTreeMap<u64, u64> = BTreeMap::new();
        self.chunks.retain(|id, list| {
            let n = list.partition_point(|c| c.piece < piece);
            if let Some(last) = n.checked_sub(1).and_then(|i| list.get(i)) {
                lost_end.insert(*id, last.end_item());
                lost.insert(TrackId(*id), n);
            }
            list.drop_front(n);
            !list.is_empty()
        });
        self.paged.retain(|id, list| {
            if let Some(end) = list.drop_before(piece) {
                let e = lost_end.entry(*id).or_default();
                *e = (*e).max(end);
                lost.entry(TrackId(*id)).or_default();
            }
            !list.is_empty()
        });
        self.page_cache.get_mut().expect("no panic holds the page cache").retain_pieces(|p| p >= piece);
        self.state_reads.get_mut().expect("no panic holds the state reads").drop_before(first);
        // the first item held, else past the last dropped: the verdicts of the chunks before it go
        for (id, end) in lost_end {
            let below = self.first_held(TrackId(id)).unwrap_or(end);
            self.verdicts.track_in(self.run, self.generation, TrackId(id)).drop_below(below);
        }
        let (verdicts, run, generation) = (&self.verdicts, self.run, self.generation);
        // the first item held, else past the last dropped: the verdicts of the blocks before it go
        let held_from = |list: &Held<ChunkRef>, n: usize| {
            list.get(n)
                .map(|c| c.first_item)
                .or_else(|| n.checked_sub(1).and_then(|i| list.get(i)).map(ChunkRef::end_item))
        };
        self.summaries.retain(|(id, level), list| {
            let n = list.partition_point(|c| c.piece < piece);
            if n > 0 {
                if let Some(below) = held_from(list, n) {
                    verdicts.summaries_in(run, generation, TrackId(*id), *level).drop_below(below);
                }
                tracks.insert(TrackId(*id));
            }
            list.drop_front(n);
            !list.is_empty()
        });
        self.series_blocks
            .get_mut()
            .expect("no panic holds the series blocks")
            .retain_pieces(|p| p >= piece);
        if let Some((cache, p)) = &self.cache {
            cache.drop_before((p.run, p.chain), p.files, self.sources.seq(self.sources.first()));
        }
        self.relation_bounds
            .get_mut()
            .expect("no panic holds the bounds kept")
            .retain(|(_, p, _, _)| *p >= piece);
        tracks.extend(lost.keys());
        self.drop_kept(&lost);
        for track in tracks.iter() {
            self.chunks_changed(*track);
        }
        true
    }

    /// Drop what the reader holds of the sources dropped between those held ([PieceSources::held]), in place, as
    /// [Self::drop_front] does for the first ones: a keep rule let go of them, behind a stretch kept. Costs the chunks held
    /// of the tracks that lost some. False when the reader reads the chain again whole: a chain of more than one track's chunks,
    /// whose records, puts or grids would have to be told apart, and one whose pieces are not numbered as their sources.
    fn drop_between(&mut self, tracks: &mut BTreeSet<TrackId>) -> bool {
        let ranges = self.sources.held();
        let held = |source: usize| ranges.iter().any(|r| r.contains(&source));
        if self.infos.numbers().iter().all(|s| held(*s)) {
            return true;
        }
        let alone = self.log.is_empty() && self.records.is_empty() && self.puts.counts().is_empty() && !self.states_lost();
        let no_grid = self.grids.get_mut().expect("no panic holds the grids").is_empty();
        if !alone || !no_grid || self.pieces.numbered().any(|(i, at)| i != at.source || at.piece != 0) {
            return false;
        }
        // the first number of each track's chunks that go, and the end of the last, to let go of their verdicts
        let mut gone: BTreeMap<TrackId, Range<u64>> = BTreeMap::new();
        for id in self.chunks.keys().chain(self.paged.keys()).map(|id| TrackId(*id)).collect::<BTreeSet<_>>() {
            let listed = self.chunks.get(&id.0).into_iter().flat_map(Held::iter).filter(|c| !held(c.piece));
            let paged = self.paged.get(&id.0).into_iter().flat_map(|l| l.pieces()).filter(|p| !held(p.piece));
            let items = listed
                .map(|c| c.first_item..c.end_item())
                .chain(paged.filter_map(|p| Some(p.least_first()?..p.end_item()?)));
            if let Some(items) = items.reduce(|a, b| a.start.min(b.start)..a.end.max(b.end)) {
                gone.insert(id, items);
            }
        }
        self.infos.retain(held);
        self.lens.retain(held);
        let (report, order) = self.link();
        self.pieces.retain(held);
        if order.as_slice() != self.pieces.as_slice() {
            return false;
        }
        self.report = report;
        self.record_marks.retain(held);
        self.walk = self.walk.filter(|w| held(w.pos));
        self.unread.retain(|(s, _)| held(*s));
        self.damage.retain(|d| held(d.source));
        self.stretches.retain(|s| held(s.at.source));
        self.attributed.retain(|(s, _)| held(*s));
        self.chunks.retain(|_, list| {
            list.retain(|c| held(c.piece));
            !list.is_empty()
        });
        self.paged.retain(|_, list| {
            list.retain_pieces(held);
            !list.is_empty()
        });
        self.page_cache.get_mut().expect("no panic holds the page cache").retain_pieces(held);
        let mut blocks: BTreeMap<(u64, u8), BTreeSet<u64>> = BTreeMap::new();
        self.summaries.retain(|key, list| {
            blocks.insert(*key, list.iter().filter(|c| !held(c.piece)).map(|c| c.first_item).collect());
            list.retain(|c| held(c.piece));
            !list.is_empty()
        });
        for ((id, level), firsts) in blocks.iter().filter(|(_, firsts)| !firsts.is_empty()) {
            tracks.insert(TrackId(*id));
            let verdicts = self.verdicts.summaries_in(self.run, self.generation, TrackId(*id), *level);
            for first in firsts {
                verdicts.drop_between(*first..first.saturating_add(1));
            }
        }
        self.series_blocks.get_mut().expect("no panic holds the series blocks").retain_pieces(held);
        self.relation_bounds
            .get_mut()
            .expect("no panic holds the bounds kept")
            .retain(|(_, p, _, _)| held(*p));
        for (track, items) in gone {
            let holes = self.holes(track);
            let verdicts = self.verdicts.track_in(self.run, self.generation, track);
            for (first, end) in holes.part_of((items.start, items.end)) {
                verdicts.drop_between(first..end);
            }
            // made again by the next read, of the chunks left
            self.directories.get_mut().expect("no panic holds the directories").remove(&track);
            self.trim_timeline(track, (0, u64::MAX), held);
            tracks.insert(track);
        }
        if let Some((cache, p)) = &self.cache {
            for (before, after) in ranges.iter().zip(ranges.iter().skip(1)) {
                let gone = self.sources.seq(before.end - 1) + 1..self.sources.seq(after.start);
                cache.drop_pieces((p.run, p.chain), p.files, gone);
            }
        }
        for track in tracks.iter() {
            self.chunks_changed(*track);
        }
        true
    }

    /// Cut the timeline kept of series track `track` to its samples in `items` that no hole holds, and to the pieces `held` is
    /// true of: made again from its stretches. One that refused a chunk is let go, made again by the next read.
    fn trim_timeline(&mut self, track: TrackId, items: (u64, u64), held: impl Fn(usize) -> bool) {
        let holes = self.holes(track);
        let timelines = self.timelines.get_mut().expect("no panic holds the timelines");
        let Some(read) = timelines.remove(&track).filter(|read| read.refused.is_empty()) else {
            return;
        };
        let mut read = Arc::unwrap_or_clone(read);
        read.pieces.retain(|p| held(*p));
        read.timeline = timeline_of(&read.timeline, items, &holes);
        timelines.insert(track, Arc::new(read));
    }

    /// The first item of track `track`'s chunks held or paged.
    fn first_held(&self, track: TrackId) -> Option<u64> {
        let held = self.chunks.get(&track.0).and_then(|list| list.first().map(|c| c.first_item));
        let paged = self.paged.get(&track.0).and_then(super::chunk_list::ChunkList::least_first);
        held.into_iter().chain(paged).min()
    }

    /// Drop the records found in the pieces before number `piece`, by the marks kept per piece.
    fn drop_records(&mut self, piece: usize, tracks: &mut BTreeSet<TrackId>) {
        self.entry_order.clear();
        // past the pieces taken: every record found goes
        let marks = match self.record_marks.get(piece) {
            Some(m) => m.clone(),
            None if piece >= self.record_marks.end() => self.records.iter().map(|(n, r)| (*n, r.len())).collect(),
            None => BTreeMap::new(),
        };
        self.record_marks.drop_before(piece);
        self.records_changed();
        for n in self.puts.drop_before(piece) {
            if let Some(def) = self.described.tracks.get(&n) {
                tracks.insert(track_def_id(def));
            }
        }
        for (n, before) in &marks {
            let Some(list) = self.records.get_mut(n) else { continue };
            list.drain(..(*before).min(list.len()));
            if *before > 0
                && let Some(def) = self.described.tracks.get(n)
            {
                tracks.insert(track_def_id(def));
            }
            if list.is_empty() {
                self.records.remove(n);
            }
        }
        for later in self.record_marks.iter_mut() {
            for (n, m) in later.iter_mut() {
                *m -= marks.get(n).copied().unwrap_or(0);
            }
        }
    }

    /// Drop from the kept per-track caches what they hold of the dropped pieces; `lost` names how many chunks each
    /// track lost. A directory drops its first chunks in place; a series timeline its first samples, made again
    /// from its stretches past them. A cache whose dropped chunks may have changed what it holds of the others (a
    /// failed directory, a timeline that refused a chunk) is let go, made again by the next read.
    fn drop_kept(&mut self, lost: &BTreeMap<TrackId, usize>) {
        // as an open sets them, from the first piece held: the same whatever this reader read of the dropped pieces
        let ends: BTreeMap<TrackId, (u64, i64)> = lost.keys().filter_map(|t| Some((*t, self.dropped_end(*t)?))).collect();
        let dirs = self.directories.get_mut().expect("no panic holds the directories");
        for (track, n) in lost {
            // a directory of paged chunks is made again: `n` counts only those held
            if !self.chunks.contains_key(&track.0) || self.paged.contains_key(&track.0) {
                dirs.remove(track);
                continue;
            }
            let Some(d) = dirs.remove(track) else { continue };
            if d.is_failed() {
                continue;
            }
            // dropped in place unless a read still holds it: a copy shares all but its last segments
            let mut d = Arc::try_unwrap(d).unwrap_or_else(|held| (*held).clone());
            d.drop_pushed(*n);
            if let Some((end, last_tick)) = ends.get(track) {
                d.set_dropped(*end, *last_tick);
            }
            dirs.insert(*track, Arc::new(d));
        }
        let first_piece = self.pieces.first();
        for track in lost.keys() {
            match self.first_held(*track) {
                Some(from) => self.trim_timeline(*track, (from, u64::MAX), |p| p >= first_piece),
                None => {
                    self.timelines.get_mut().expect("no panic holds the timelines").remove(track);
                }
            }
        }
    }

    /// Records found of each track by number.
    fn record_counts(&self) -> Counts {
        let records = self.records.iter().map(|(n, r)| (*n, r.len())).collect();
        let log = self.described.tracks.keys().map(|n| (*n, self.log.changes(*n))).collect();
        (records, log, self.puts.counts())
    }

    /// Add to `tracks` those whose records or live log items changed since `before` ([Self::record_counts]).
    fn changed_records(&self, before: &Counts, tracks: &mut BTreeSet<TrackId>) {
        let (records, log, puts) = self.record_counts();
        let changed = records.iter().filter(|(n, r)| before.0.get(n) != Some(r)).map(|(n, _)| n);
        let puts = puts.iter().filter(|(n, p)| before.2.get(n) != Some(p)).map(|(n, _)| n);
        for n in changed.chain(puts) {
            if let Some(def) = self.described.tracks.get(n) {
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
        let paged = self.paged_dirs.get_mut().expect("no panic holds the paged directories");
        let nodes = self.event_nodes.get_mut().expect("no panic holds the leaf nodes kept");
        let timelines = self.timelines.get_mut().expect("no panic holds the timelines");
        let grids = self.grids.get_mut().expect("no panic holds the grid indexes");
        for id in redefined {
            dirs.remove(&id);
            paged.remove(&id);
            nodes.remove(&id);
            timelines.remove(&id);
            grids.remove(&id);
        }
    }

    /// Merge the blocks `added` into the reader's lists as an open sorts them, and extend the kept caches of each track
    /// with them; a track that got a chunk before its newest has its caches dropped, made again by the next read. The
    /// tracks that only grew, each with the least first item added ([Refreshed::grown]). Grid blocks go to
    /// [Self::grids_added] instead.
    fn merge(&mut self, added: Added, tracks: &mut BTreeSet<TrackId>) -> BTreeMap<TrackId, u64> {
        let mut from: BTreeMap<TrackId, u64> = BTreeMap::new();
        let mut least = |track: TrackId, item: u64| {
            from.entry(track).and_modify(|f| *f = (*f).min(item)).or_insert(item);
        };
        let (appended, reordered) = self.merge_chunks(added.chunks, tracks, &mut least);
        let mut paged = BTreeSet::new();
        self.merge_pages(added.pages, added.walked, &mut paged);
        tracks.extend(paged.iter().copied());
        let trees = self.merge_summaries(added.summaries, tracks, &mut least);
        {
            let dirs = self.directories.get_mut().expect("no panic holds the directories");
            let timelines = self.timelines.get_mut().expect("no panic holds the timelines");
            for id in &reordered {
                dirs.remove(id);
                timelines.remove(id);
            }
        }
        let grown = appended.keys().chain(&trees).filter(|t| !reordered.contains(*t)).copied().collect::<BTreeSet<_>>();
        for track in &grown {
            // a paged list takes the new blocks first: the directory takes them from it
            match from.get(track).filter(|_| !paged.contains(track)) {
                Some(f) => self.chunks_grew(*track, *f),
                None => self.chunks_changed(*track),
            }
            self.extend_directory(*track, appended.get(track).copied());
        }
        from.retain(|t, _| grown.contains(t) && !paged.contains(t));
        from
    }

    /// Merge the chunks `added` by track into the reader's lists, each track that got one into `tracks` and its least
    /// first item added to `least`. The tracks whose chunks were all appended, with how many they had, and those whose
    /// order changed.
    fn merge_chunks(
        &mut self,
        added: BTreeMap<u64, Vec<ChunkRef>>,
        tracks: &mut BTreeSet<TrackId>,
        least: &mut impl FnMut(TrackId, u64),
    ) -> (BTreeMap<TrackId, usize>, BTreeSet<TrackId>) {
        let mut appended = BTreeMap::new();
        let mut reordered = BTreeSet::new();
        for (id, new) in added {
            let list = self.chunks.entry(id).or_default();
            let old = list.len();
            let mut inside = false;
            for c in new {
                let place = |c: &ChunkRef| (c.first_item, c.first_tick);
                if list.last().is_none_or(|l| place(&c) > place(l) && !c.is_same(l)) {
                    list.push(c);
                    continue;
                }
                // the same chunk found again: the first one stays
                let p = list.partition_point(|l| place(l) < place(&c));
                let is_held = [p.checked_sub(1), Some(p)].into_iter().flatten().any(|n| list.get(n).is_some_and(|l| c.is_same(l)));
                if !is_held {
                    list.insert(p, c);
                    inside = true;
                }
            }
            if list.len() != old {
                tracks.insert(TrackId(id));
                if let Some(c) = list.get(old) {
                    least(TrackId(id), c.first_item);
                }
                if inside {
                    reordered.insert(TrackId(id))
                } else {
                    appended.insert(TrackId(id), old).is_none()
                };
            }
        }
        (appended, reordered)
    }

    /// Merge the summary blocks `added` by track and level into the reader's lists, each track that got one into
    /// `tracks` and its least first item added to `least`. The item trees that grew: their leaf nodes are read past
    /// those kept.
    fn merge_summaries(
        &mut self,
        added: BTreeMap<(u64, u8), Vec<ChunkRef>>,
        tracks: &mut BTreeSet<TrackId>,
        least: &mut impl FnMut(TrackId, u64),
    ) -> BTreeSet<TrackId> {
        let mut trees = BTreeSet::new();
        for ((id, level), new) in added {
            let list = self.summaries.entry((id, level)).or_default();
            let mut changed = false;
            for c in new {
                // of one first item the block covering the most stays, the first found of those
                match list.binary_search_by_key(&c.first_item, |l| l.first_item) {
                    Ok(p) => {
                        if let Some(kept) = list.get_mut(p).filter(|k| k.count < c.count) {
                            *kept = c;
                            changed = true;
                            least(TrackId(id), c.first_item);
                        }
                    }
                    Err(p) => {
                        list.insert(p, c);
                        changed = true;
                        least(TrackId(id), c.first_item);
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
        trees
    }

    /// Append the pages `pages` of closed pieces found to the chunk tracks' lists, their directories made again by the
    /// next read; `walked`: the piece a walk read to its tail, whose chunks held for those tracks go.
    fn merge_pages(
        &mut self,
        pages: BTreeMap<u64, Vec<super::chunk_list::PagedPiece>>,
        walked: Option<usize>,
        tracks: &mut BTreeSet<TrackId>,
    ) {
        if let Some(walked) = walked {
            self.unhold_walked(walked, &pages);
        }
        // a track's closed pieces found are paged after those paged before
        for (id, new) in pages {
            if new.is_empty() {
                continue;
            }
            tracks.insert(TrackId(id));
            self.directories.get_mut().expect("no panic holds the directories").remove(&TrackId(id));
            match self.paged.entry(id) {
                std::collections::btree_map::Entry::Occupied(mut e) => e.get_mut().append(new),
                std::collections::btree_map::Entry::Vacant(e) => {
                    e.insert(super::chunk_list::ChunkList::new(new));
                }
            }
        }
    }

    /// Let go of the chunks and summary blocks of piece `walked` held of the tracks that `pages` pages it for, and of
    /// their timelines and directories, which the next read builds again from the pages.
    fn unhold_walked(&mut self, walked: usize, pages: &BTreeMap<u64, Vec<super::chunk_list::PagedPiece>>) {
        let ids: BTreeSet<u64> = pages.iter().filter(|(_, v)| v.iter().any(|p| p.piece == walked)).map(|(id, _)| *id).collect();
        // in place: a copy of each list would cost every chunk held at each cut
        self.chunks.retain(|id, list| {
            if ids.contains(id) {
                list.retain(|c| c.piece != walked);
            }
            !list.is_empty()
        });
        self.summaries.retain(|(id, _), list| {
            if ids.contains(id) {
                list.retain(|c| c.piece != walked);
            }
            !list.is_empty()
        });
        let timelines = self.timelines.get_mut().expect("no panic holds the timelines");
        let dirs = self.directories.get_mut().expect("no panic holds the directories");
        for id in &ids {
            timelines.remove(&TrackId(*id));
            dirs.remove(&TrackId(*id));
        }
    }

    /// Extend the kept whole directory of `track` with its chunks from `from` on (None: no new chunk). A series
    /// timeline is extended by the next read that reaches past it; a paged directory is made again by the next read.
    fn extend_directory(&mut self, track: TrackId, from: Option<usize>) {
        let Some(from) = from else { return };
        // what the directory takes is read before it leaves the map, so no read in between makes another one
        let entries: Vec<_> = self.held_chunks(track).iter_in(from..usize::MAX).map(|c| self.entry(c)).collect();
        let dirs = self.directories.get_mut().expect("no panic holds the directories");
        let Some(d) = dirs.remove(&track) else { return };
        // extended in place unless a read still holds it: a copy shares all but its last segments
        let mut d = Arc::try_unwrap(d).unwrap_or_else(|held| (*held).clone());
        for e in entries {
            d.push(e, None);
        }
        dirs.insert(track, Arc::new(d));
    }
}

/// `timeline` with only its samples of `items` that no hole of `holes` holds: its stretches pushed again, cut there.
fn timeline_of(timeline: &ww_tape::SeriesTimeline, items: (u64, u64), holes: &crate::keep_hole::Gone) -> ww_tape::SeriesTimeline {
    let mut out = ww_tape::SeriesTimeline::new(timeline.period());
    for s in timeline.stretches() {
        let part = (s.first_item.get().max(items.0), s.end_item.get().min(items.1));
        for (mut at, end) in holes.left_of(part) {
            while at < end {
                let count = u32::try_from(end - at).unwrap_or(u32::MAX);
                out.push(ww_tape::ItemNum::new(at), count, s.grid)
                    .expect("a stretch of a timeline is pushed again as it was taken");
                at += u64::from(count);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;
    use ww_tape::sink::MemError;
    use ww_tape::{SyncPolicy, TrackDefOwned};
    use ww_version::{FullVersionOwned, VersionOwned};

    use super::*;
    use crate::{EventsWriter, MEMORY_BYTES_MIN, MemoryBound, MemoryChain, Rescanned, RunOptions, RunWriter};

    /// A piece in memory whose read number `fail_at` fails, counting reads in `reads`.
    struct FailingTape {
        tape: Arc<crate::ProjectPiece>,
        reads: Arc<AtomicU64>,
        fail_at: Arc<AtomicU64>,
    }

    impl ByteSource for FailingTape {
        type Error = crate::PieceError;

        fn size(&self) -> Result<u64, crate::PieceError> {
            self.tape.size()
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), crate::PieceError> {
            if self.reads.fetch_add(1, Ordering::Relaxed) == self.fail_at.load(Ordering::Relaxed) {
                return Err(crate::PieceError::Memory(MemError::OutOfRange));
            }
            self.tape.read_at(offset, buf)
        }
    }

    /// A memory run's pieces, one of whose reads fails ([FailingTape]).
    #[derive(Clone)]
    struct Failing {
        chain: MemoryChain,
        reads: Arc<AtomicU64>,
        fail_at: Arc<AtomicU64>,
    }

    impl PieceSources for Failing {
        type Error = crate::PieceError;
        type Source = FailingTape;

        fn count(&self) -> usize {
            self.chain.count()
        }

        fn first(&self) -> usize {
            self.chain.first()
        }

        fn open(&self, i: usize) -> Result<Arc<FailingTape>, StoreError> {
            let (reads, fail_at) = (Arc::clone(&self.reads), Arc::clone(&self.fail_at));
            Ok(Arc::new(FailingTape { tape: self.chain.open(i)?, reads, fail_at }))
        }

        fn in_memory(&self) -> bool {
            true
        }

        fn rescan(&mut self) -> Result<Rescanned, StoreError> {
            self.chain.rescan()
        }
    }

    fn def() -> TrackDefOwned {
        TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("ev")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: Vec::new(),
            items: ww_tape::ItemsOwned::WireWeaver {
                api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
                bundle: vec![],
                path: vec![UNib32(1)],
                keys: vec![],
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: "ev".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Instants, flags: true }),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    }

    /// A run in memory at the least bound, its pieces cut every 4 chunks, of one events track.
    fn memory_run() -> (RunWriter, EventsWriter) {
        let rec = RunRecordOwned {
            producer: ProducerOwned {
                id: "t".into(),
                version: FullVersionOwned::new("x".into(), VersionOwned::new(0, 1, 0)),
                git_sha: "0".into(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        };
        let mut o = RunOptions::deterministic();
        o.sync = SyncPolicy::None;
        o.cut.chunks = exact_units::Count::new(4);
        let options = crate::ProjectOptions { cut: o.cut, ..crate::ProjectOptions::deterministic() };
        let project = crate::ProjectFile::memory(options, MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("project");
        let mut w = RunWriter::begin_in(&project, &rec, o).expect("begin");
        let c =
            Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
        w.add_clock(&c).expect("clock");
        let ev = w.add_events_track(&def()).expect("track");
        (w, ev)
    }

    /// Five items at second `s`, sealed into a chunk.
    fn second(ev: &mut EventsWriter, s: i64) {
        for k in 0..5 {
            let t = s * 1_000_000_000 + k * 100_000_000;
            ev.push(Tick(t), Tick(t), 0, b"tick").expect("push");
        }
        ev.seal().expect("seal");
    }

    /// A refresh that meets a read error and still returns leaves the directory of an events track with the leaf
    /// nodes a fresh open reads, whichever of its reads failed: the read of the new leaf nodes, its last, fails without
    /// failing the refresh, and the directory is then made again by the next read, not kept behind.
    #[test]
    fn a_refresh_whose_leaf_nodes_did_not_read_keeps_no_directory_behind() {
        let (w, mut ev) = memory_run();
        let id = track_def_id(&def());
        for s in 0..12 {
            second(&mut ev, s);
        }
        let reader = || {
            let (reads, fail_at) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(u64::MAX)));
            let chain = w.memory_chain().expect("listed").expect("in memory");
            let sources = Failing { chain, reads: Arc::clone(&reads), fail_at: Arc::clone(&fail_at) };
            let r = ChainReader::open_as(sources, ReadMode::Prefix, w.owner()).expect("open");
            r.event_reads(id).expect("reads");
            (r, reads, fail_at)
        };
        // one reader per read of the refresh to fail, and one more that fails none
        let mut readers: Vec<_> = (0..100).map(|_| reader()).collect();
        // a piece cut: the refresh reads the new leaf nodes
        for s in 12..16 {
            second(&mut ev, s);
        }
        let fresh = ChainReader::open_as(w.memory_chain().expect("listed").expect("in memory"), ReadMode::Prefix, w.owner()).expect("open");
        let want = fresh.event_reads(id).expect("reads").directory().nodes().to_vec();
        let mut returned = 0;
        for (i, (r, reads, fail_at)) in readers.iter_mut().enumerate() {
            reads.store(0, Ordering::Relaxed);
            fail_at.store(u64::try_from(i).expect("small"), Ordering::Relaxed);
            let got = r.refresh();
            fail_at.store(u64::MAX, Ordering::Relaxed);
            let read = reads.load(Ordering::Relaxed);
            if got.is_ok() {
                returned += 1;
                assert_eq!(r.event_reads(id).expect("reads").directory().nodes().to_vec(), want, "read {i} of {read} failed");
            }
            assert!(read < 100, "a refresh of {read} reads: more readers needed");
        }
        assert!(returned > 1, "{returned} refreshes returned");
    }

    /// A fresh reader's first event reads, one of whose reads fails, leave the next reads with the leaf nodes a fresh
    /// open reads: a directory whose item tree did not read is not kept as made with it.
    #[test]
    fn a_first_read_whose_leaf_nodes_did_not_read_keeps_no_directory_short() {
        let (w, mut ev) = memory_run();
        let id = track_def_id(&def());
        for s in 0..16 {
            second(&mut ev, s);
        }
        let fresh = ChainReader::open_as(w.memory_chain().expect("listed").expect("in memory"), ReadMode::Prefix, w.owner()).expect("open");
        let want = fresh.event_reads(id).expect("reads").directory().nodes().to_vec();
        assert!(want.len() > 1, "{} leaf nodes", want.len());
        let mut i = 0;
        loop {
            let (reads, fail_at) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(u64::MAX)));
            let chain = w.memory_chain().expect("listed").expect("in memory");
            let sources = Failing { chain, reads: Arc::clone(&reads), fail_at: Arc::clone(&fail_at) };
            let r = ChainReader::open_as(sources, ReadMode::Prefix, w.owner()).expect("open");
            reads.store(0, Ordering::Relaxed);
            fail_at.store(i, Ordering::Relaxed);
            let first = r.event_reads(id).map(|e| e.directory().nodes().to_vec().len());
            fail_at.store(u64::MAX, Ordering::Relaxed);
            let read = reads.load(Ordering::Relaxed);
            assert_eq!(
                r.event_reads(id).expect("reads").directory().nodes().to_vec(),
                want,
                "read {i} of {read} failed: {first:?}"
            );
            if i >= read {
                break;
            }
            i += 1;
        }
        assert!(i > 1, "a first read of {i} reads");
    }
}
