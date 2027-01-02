//! An events track's, a series' or a bank's chunks as the pages of its closed pieces' index entries (TL-98).
//!
//! An open reads, per closed piece, the heads of its final index and the page rows of each track list: the entries of
//! an events or series track's chunk and summary lists stay on disk ([PagedPiece]). A read of a range of items takes
//! the pages whose rows hold it ([ChainReader::chunks_in]), kept in a page cache of its reader that a budget bounds
//! ([ChainReader::set_index_pages_bytes_max]). A read of the whole list ([ChainReader::chunks]) reads every page once
//! and keeps the list, as an open kept it before. The track's summary blocks are listed per level on first ask from that
//! level's own pages ([PagedPiece::summaries]), each piece's kept: no chunk page is read for them.
//!
//! A refresh keeps the pages: the pieces it finds closed are paged as an open pages them and appended, the pieces it
//! drops let go with their pages; a page is kept in the cache by its piece's number in the reader, which a drop keeps.
//!
//! A page whose bytes don't read is damage ([ChainReader::damage]): its chunks are not listed, those of the other pages
//! of its piece are. The entries of pieces a scan read, a piece being written and those a salvage walks are held as
//! an open took them.

use super::shared_pages::{is_sound, read_entries};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use eventfull_core::TrackId;
use ww_tape::index::IndexEntry;
use ww_tape::{BlockKind, ByteSource, IndexPage, ItemNum, PageRow, PieceInfo, ReadError, StretchRow, TapeReader};
use ww_tape_summary::LEVEL_MAX;

use super::known::{KnownDefinitions, PieceDefinitions};
use super::together::Together;
use super::{ChainReader, ChunkRef, Damage, Held, chunk_ref, series_summaries::keep_fullest, source_err};
use crate::describe::Defined;
use crate::error::StoreError;
use crate::held_bytes::{of_list, of_map_with, of_part};
use crate::kinds::is_chunk;
use crate::sources::PieceSources;
use crate::sync::Mutex;

/// Bytes of index entries a reader keeps of the pages it read for ranges, by default
/// ([ChainReader::set_index_pages_bytes_max]): 32 Ki entries.
pub const INDEX_PAGES_BYTES_DEFAULT: usize = 4 << 20;

/// Why pass one found nothing of a piece read by its pages ([paged_entries]).
pub(crate) enum Found<E> {
    /// Its index didn't read
    Read(ReadError<E>),
    /// The lookup of the definitions in force failed, which no damage does
    Definitions(ReadError<E>),
}

/// What pass one takes of a piece: the entries read, the pages left unread with the stretches of their series tracks,
/// the definitions in force when looked up.
pub(crate) type FoundEntries = (Vec<IndexEntry>, PagesFound, PieceDefinitions);

/// The pages of a closed piece's events and series tracks, their entries unread, and each such track's stretches by
/// id ([Stretches]), no entry where the id's chunks in the piece go by several track numbers or by one that is not
/// known unread; and the pages of its state tracks' puts, unread ([TapeReader::state_pages]).
#[derive(Debug, Clone, Default)]
pub(crate) struct PagesFound {
    pub pages: Vec<IndexPage>,
    pub stretches: BTreeMap<u64, Stretches>,
    pub puts: Vec<IndexPage>,
    /// The pages that name no one run, by track id, as the project file's index filed them for all its readers
    /// ([project_index](super::project_index)): a reader takes those of its tracks' ids that [Self::pages] holds none of.
    /// Empty where each reader finds its pages itself
    pub shared: Arc<BTreeMap<u64, TrackPages>>,
}

impl PagesFound {
    /// Whether the piece lists chunks in pages.
    pub(crate) fn has_chunks(&self) -> bool {
        !self.pages.is_empty() || !self.shared.is_empty()
    }

    /// The pages of track id `id`, in no order.
    pub(crate) fn of_track(&self, id: u64) -> impl Iterator<Item = &IndexPage> {
        let own = self.pages.iter().filter(move |p| p.track_id.get() == id);
        let levels = self.shared.get(&id).into_iter().flat_map(|t| t.levels.values().chain([&t.chunks]));
        own.chain(levels.flat_map(|list| list.iter()))
    }
}

/// The pages of one track id in a closed piece, in the order the piece lists them.
#[derive(Debug, Clone)]
pub(crate) struct TrackPages {
    /// Those of its chunks' lists
    pub chunks: Arc<[IndexPage]>,
    /// Those of its summary blocks' lists, by level
    pub levels: BTreeMap<u8, Arc<[IndexPage]>>,
    pub stretches: Option<Stretches>,
}

impl TrackPages {
    /// `pages`, those of one track id, with the stretches the piece states of it.
    pub(crate) fn of(pages: Vec<IndexPage>, stretches: Option<Stretches>) -> Self {
        let (summary, chunks): (Vec<IndexPage>, Vec<IndexPage>) = pages.into_iter().partition(|p| p.key.kind == BlockKind::Summary);
        let mut levels: BTreeMap<u8, Vec<IndexPage>> = BTreeMap::new();
        for p in summary {
            levels.entry(p.key.level).or_default().push(p);
        }
        Self {
            chunks: chunks.into(),
            levels: levels.into_iter().map(|(level, pages)| (level, pages.into())).collect(),
            stretches,
        }
    }
}

/// A series track's stretches in a closed piece whose chunks of the track's id all go by one track number.
#[derive(Debug, Clone)]
pub(crate) struct Stretches {
    /// The track number of every series chunk of the id in the piece: the stretches are those of the run it is of.
    pub number: u32,
    /// None where the piece states none ([TapeReader::series_stretches]) or they don't read.
    pub rows: Option<Arc<[StretchRow]>>,
}

/// The track number every series chunk of level 0 that `pages`, a piece's pages of one track id, list goes by, where
/// their rows state it ([PageRow::number]): None when a row states none, the rows state several, or no such page is
/// among them.
fn one_number<'a>(pages: impl Iterator<Item = &'a IndexPage>) -> Option<u32> {
    let mut numbers = pages.filter(|p| p.key == ww_tape::index::ListKey::SERIES).map(|p| p.row.number);
    let first = numbers.next()??;
    numbers.all(|n| n == Some(first)).then_some(first)
}

/// The entries of closed piece `piece` of `t` except the chunk and summary lists of its events and series tracks,
/// whose pages are given unread: the tracks a definition in force at the piece's end names; and the lists of its state
/// tracks' puts, given unread too. Other records and the lists of tracks no definition names are read, each page
/// checked against its row as [TapeReader::entries] checks a piece's. The definitions in force at its end as `known`
/// gives them ([KnownDefinitions::at_end]), `ahead` told of the entries before their blocks are read.
pub(crate) fn paged_entries<S: ByteSource + ?Sized>(
    t: &TapeReader<&S>,
    piece: usize,
    known: &mut KnownDefinitions,
    ahead: super::Ahead<'_>,
) -> Result<FoundEntries, Found<S::Error>> {
    entries_by_pages(t, piece, DefinedBy::Piece(known), Some(ahead))
}

/// Where [older_entries] takes the definitions of a piece from.
pub(crate) enum DefinedBy<'a> {
    /// The piece's own index, those known already not read again
    Piece(&'a mut KnownDefinitions),
    /// A later piece, which holds them all: these are the tracks they define. The pages that list the piece's own are left
    /// out, and none is given
    Later(&'a [Defined]),
}

/// [paged_entries] of a piece before the newest, its definitions as `by` says: nothing is read ahead. Its blocks of records with a
/// track, entries and live logs, are left out, the index pages that list them unread.
pub(crate) fn older_entries<S: ByteSource + ?Sized>(
    t: &TapeReader<&S>,
    piece: usize,
    by: DefinedBy<'_>,
) -> Result<FoundEntries, Found<S::Error>> {
    entries_by_pages(t, piece, by, None)
}

/// The entries of [paged_entries], or of [older_entries] without `ahead`.
fn entries_by_pages<S: ByteSource + ?Sized>(
    t: &TapeReader<&S>,
    piece: usize,
    by: DefinedBy<'_>,
    ahead: Option<super::Ahead<'_>>,
) -> Result<FoundEntries, Found<S::Error>> {
    let pages = t.piece_pages(piece).map_err(Found::Read)?;
    let listed = |p: &IndexPage| is_chunk(p.key.kind) || p.key.kind == BlockKind::Summary;
    let puts = |p: &IndexPage| p.track_id == ww_tape::index::STATE_TRACK_ID && p.key.state_track != 0;
    // a page lists blocks of one kind and track
    let is_state = |p: &IndexPage| p.track_id == ww_tape::index::STATE_TRACK_ID;
    let has_own = matches!(by, DefinedBy::Piece(_));
    let left_out = |p: &IndexPage| {
        if is_state(p) {
            !has_own && p.key.state_track == 0
        } else {
            ahead.is_none() && p.key.kind == BlockKind::Records
        }
    };
    let mut entries = Vec::new();
    let mut found = PagesFound::default();
    for page in pages.iter().filter(|p| !listed(p) && !left_out(p)) {
        if puts(page) {
            found.puts.push(*page);
        } else {
            entries.extend(t.page_entries(piece, page).map_err(Found::Read)?);
        }
    }
    entries.sort_by_key(|e| e.offset);
    if let (Some(ahead), Some(info)) = (ahead, t.pieces().get(piece)) {
        ahead(info, &entries);
    }
    let (definitions, defined) = match by {
        DefinedBy::Piece(known) => {
            let at = known.at_end(t, piece, &entries).map_err(Found::Definitions)?;
            let defined: Vec<Defined> = at.items.iter().flat_map(|(_, d)| d.tracks.iter().copied()).collect();
            (at, std::borrow::Cow::Owned(defined))
        }
        DefinedBy::Later(defined) => (PieceDefinitions::default(), std::borrow::Cow::Borrowed(defined)),
    };
    // each track id defined: whether any definition makes it a series, and the numbers it goes by
    let mut kinds: BTreeMap<u64, (bool, BTreeSet<u32>)> = BTreeMap::new();
    for t in defined.iter() {
        let (series, numbers) = kinds.entry(t.id.0).or_default();
        *series |= t.series;
        numbers.insert(t.number);
    }
    for page in pages.into_iter().filter(listed) {
        if kinds.contains_key(&page.track_id.get()) {
            found.pages.push(page);
        } else if puts(&page) {
            found.puts.push(page);
        } else {
            entries.extend(t.page_entries(piece, &page).map_err(Found::Read)?);
        }
    }
    entries.sort_by_key(|e| e.offset);
    if !ww_tape::index::in_file_order(&entries) {
        return Err(Found::Read(ReadError::Index(ww_tape::IndexError::BadEntries)));
    }
    // the index states stretches by id alone: runs of one identity with chunks in the piece have theirs joined, so each
    // run's timeline is left to its own entries and heads. They are one run's where the definitions give the id one
    // number, or the rows of the id's pages state one number for every chunk
    let number = |id: ww_tape::TrackId| match kinds.get(&id.get()) {
        Some((true, numbers)) if numbers.len() == 1 => numbers.first().copied(),
        Some((true, _)) => one_number(found.pages.iter().filter(|p| p.track_id == id)),
        _ => None,
    };
    let ids: BTreeSet<ww_tape::TrackId> = found.pages.iter().map(|p| p.track_id).collect();
    for (id, number) in ids.into_iter().filter_map(|id| Some((id, number(id)?))) {
        let rows = match t.series_stretches(piece, id) {
            Ok(rows) => rows.map(Arc::from),
            Err(ReadError::Source(e)) => return Err(Found::Read(ReadError::Source(e))),
            // stretches that don't read leave the piece's timeline to its entries and heads
            Err(_) => None,
        };
        found.stretches.insert(id.get(), Stretches { number, rows });
    }
    Ok((entries, found, definitions))
}

/// The pages of a series track in one closed piece of a chain, and the numbers whose chunks a reader takes of them.
#[derive(Debug, Clone)]
pub(crate) struct PagedPiece {
    /// The piece's number in the reader ([ChunkRef::piece])
    pub piece: usize,
    /// The piece's source and where the piece starts in it
    pub source: usize,
    pub start: u64,
    /// The track numbers of the track's id the reader takes, by the definitions in force at the piece's end
    pub numbers: Vec<u32>,
    /// Whether the reader takes the store's own numbers, which no definition names ([Described::reads])
    ///
    /// [Described::reads]: crate::describe::Described::reads
    pub lineage: bool,
    /// The pages of its chunks' lists: events, series and levels chunks of every level
    pub pages: Arc<[IndexPage]>,
    /// The track's stretches as the piece states them, in sample order: None where it states none, they don't read, or
    /// the id's chunks in the piece are not all of a number the reader takes ([Stretches])
    pub stretches: Option<Arc<[StretchRow]>>,
    /// The pages of its summary blocks' lists by level, the blocks they list read on first ask
    pub summaries: BTreeMap<u8, LevelPages>,
}

/// The pages of one summary level of a track in a piece, of every tree, and the blocks they list in page order, read
/// on first ask.
#[derive(Debug, Clone, Default)]
pub(crate) struct LevelPages {
    pub pages: Arc<[IndexPage]>,
    pub blocks: OnceLock<Vec<ChunkRef>>,
}

impl LevelPages {
    /// `pages`, those of a level, their blocks not read yet.
    pub(super) fn unread(pages: &Arc<[IndexPage]>) -> Self {
        Self { pages: Arc::clone(pages), blocks: OnceLock::new() }
    }
}

impl PagedPiece {
    /// Whether the reader takes the chunks of track number `number`, as an open takes an entry's.
    pub(super) fn takes(&self, number: u32) -> bool {
        self.numbers.contains(&number) || (self.lineage && number >= crate::input::LINEAGE_TRACK)
    }

    /// The least first item the rows of its pages name: no chunk of the piece starts before it.
    pub(super) fn least_first(&self) -> Option<u64> {
        self.pages.iter().map(|p| p.row.first_item.get()).min()
    }

    /// The end of the items the rows of its pages name: no chunk of the piece holds an item past it.
    pub(super) fn end_item(&self) -> Option<u64> {
        self.pages.iter().map(|p| p.row.end_item.get()).max()
    }
}

/// A series track's chunks in the closed pieces read by their page rows, in chain order, and the whole list once read.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChunkList {
    pieces: Vec<PagedPiece>,
    full: OnceLock<Full>,
    /// The track's summary blocks of each level, by first item, those held with those of the pages: listed on first ask
    summaries: [OnceLock<Held<ChunkRef>>; LEVELS],
    /// The pages by each [Rows] kind's bounds of their rows, made on first ask
    indexes: [OnceLock<PageIndex>; ROW_KINDS],
    /// The pages as (the end of the items their row names, paged piece, page), greatest end first: where the last
    /// chunk is looked for ([ChainReader::last_chunk]), made on first ask
    ends: OnceLock<Vec<(u64, usize, usize)>>,
}

impl ChunkList {
    /// About how many bytes the pages and the lists made of them take.
    pub(super) fn held_bytes(&self) -> usize {
        let of_level = |l: &LevelPages| of_part(&l.pages) + l.blocks.get().map_or(0, of_list);
        let of_piece = |p: &PagedPiece| {
            let stretches = p.stretches.as_ref().map_or(0, |s| size_of_val(&**s));
            of_list(&p.numbers) + of_part(&p.pages) + stretches + of_map_with(&p.summaries, of_level)
        };
        let of_index = |i: &PageIndex| of_list(&i.by_low) + of_list(&i.high_max) + of_list(&i.unbounded);
        of_list(&self.pieces)
            + self.pieces.iter().map(of_piece).sum::<usize>()
            + self.full.get().map_or(0, |f| f.chunks.held_bytes())
            + self.summaries.iter().filter_map(OnceLock::get).map(Held::held_bytes).sum::<usize>()
            + self.indexes.iter().filter_map(OnceLock::get).map(of_index).sum::<usize>()
            + self.ends.get().map_or(0, of_list)
    }
}

/// Which of a track's lists are asked for ([ChainReader::ask_lists]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lists {
    /// Those of its summary blocks of every level
    Summaries,
    /// Those and the ones of its chunks
    All,
}

/// Summary levels a track may have.
const LEVELS: usize = LEVEL_MAX as usize + 1;

/// Kinds of [Rows].
const ROW_KINDS: usize = 3;

/// Which chunks a read through the page rows takes ([ChainReader::chunks_where]): a page is read only when its row
/// says it may hold one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rows {
    /// Those holding an item of `start..end`
    Items { start: u64, end: u64 },
    /// Those whose range relation's values may lie in `lo..=hi`: their entry's range reaches into it, or they state
    /// none
    Values { lo: u64, hi: u64 },
    /// Those that may hold an item enclosing ticks `start..=end`: starting at or before `start`, reaching `end`
    Encloses { start: i64, end: i64 },
}

impl Rows {
    /// The place of its kind among a list's indexes.
    fn kind(self) -> usize {
        match self {
            Self::Items { .. } => 0,
            Self::Values { .. } => 1,
            Self::Encloses { .. } => 2,
        }
    }

    /// The bounds of `row` its kind's index orders pages by; None where the row states none.
    fn bounds_of(kind: usize, row: &PageRow) -> Option<(u64, u64)> {
        match kind {
            0 => Some((row.first_item.get(), row.end_item.get())),
            1 => row.range,
            _ => Some((tick_key(row.first_tick), tick_key(row.latest_end))),
        }
    }

    /// The query on its index: the pages whose low bound is at most the first, whose high bound at least the second.
    /// None where no page can hold a chunk.
    fn query(self) -> Option<(u64, u64)> {
        match self {
            Self::Items { start, end } => (start < end).then_some((end.checked_sub(1)?, start.checked_add(1)?)),
            Self::Values { lo, hi } => (lo <= hi).then_some((hi, lo)),
            Self::Encloses { start, end } => Some((tick_key(start), tick_key(end))),
        }
    }

    /// Whether a page of row `row` may hold a chunk it takes.
    fn page(self, row: &PageRow) -> bool {
        match self {
            Self::Items { start, end } => row.holds_items(ItemNum::new(start), ItemNum::new(end)),
            Self::Values { lo, hi } => row.range.is_none_or(|(l, h)| l <= hi && h >= lo),
            Self::Encloses { start, end } => row.first_tick <= start && row.latest_end >= end,
        }
    }

    /// Whether chunk `c` of a page read may share its first item with a chunk it takes: kept from that read, so the
    /// page need not be read again for them. A chunk it takes starts before the end of its items.
    fn may_share_first(self, c: &ChunkRef) -> bool {
        match self {
            Self::Items { end, .. } => c.first_item < end,
            Self::Values { .. } | Self::Encloses { .. } => true,
        }
    }

    /// Whether it takes chunk `c`.
    pub(crate) fn chunk(self, c: &ChunkRef) -> bool {
        self.holds(c.first_item..c.end_item(), c.range, (c.first_tick, c.latest_end))
    }

    /// Whether it takes a chunk of items `items`, range `range`, first tick and latest end `ticks`.
    pub(crate) fn holds(self, items: Range<u64>, range: Option<(u64, u64)>, (first_tick, latest_end): (i64, i64)) -> bool {
        match self {
            Self::Items { start, end } => items.start < end && items.end > start,
            Self::Values { lo, hi } => range.is_none_or(|(l, h)| l <= hi && h >= lo),
            Self::Encloses { start, end } => first_tick <= start && latest_end >= end,
        }
    }
}

/// Tick `t` as a key that sorts as ticks do.
fn tick_key(t: i64) -> u64 {
    t.cast_unsigned() ^ (1 << 63)
}

/// A list's pages by the bounds one kind of [Rows] takes of their rows: an interval index, so a read finds the pages
/// that may hold its chunks without passing every row.
#[derive(Debug, Clone, Default)]
struct PageIndex {
    /// (low bound, high bound, paged piece, page), by low bound
    by_low: Vec<(u64, u64, usize, usize)>,
    /// The largest high bound of `by_low` up to each place
    high_max: Vec<u64>,
    /// The pages whose rows state no bounds of the kind: each may hold a chunk
    unbounded: Vec<(usize, usize)>,
}

impl PageIndex {
    /// The index of the pages of `pieces` by the bounds of kind `kind`.
    fn new(pieces: &[PagedPiece], kind: usize) -> Self {
        let mut index = Self::default();
        for (n, pp) in pieces.iter().enumerate() {
            for (k, page) in pp.pages.iter().enumerate() {
                match Rows::bounds_of(kind, &page.row) {
                    Some((low, high)) => index.by_low.push((low, high, n, k)),
                    None => index.unbounded.push((n, k)),
                }
            }
        }
        index.by_low.sort_unstable();
        let mut max = 0;
        index.high_max = index
            .by_low
            .iter()
            .map(|(_, h, _, _)| {
                max = max.max(*h);
                max
            })
            .collect();
        index
    }

    /// The pages whose low bound is at most `low_max` and whose high bound is at least `high_min`, and those without
    /// bounds, to `f`, in no order: from the last page whose low bound is in reach back to where no high bound before
    /// reaches `high_min`.
    fn each<E>(&self, (low_max, high_min): (u64, u64), mut f: impl FnMut(usize, usize) -> Result<(), E>) -> Result<(), E> {
        let cut = self.by_low.partition_point(|(l, _, _, _)| *l <= low_max);
        for i in (0..cut).rev() {
            if self.high_max.get(i).is_none_or(|m| *m < high_min) {
                break;
            }
            let (_, high, n, k) = *self.by_low.get(i).expect("i is below the cut");
            if high >= high_min {
                f(n, k)?;
            }
        }
        for (n, k) in &self.unbounded {
            f(*n, *k)?;
        }
        Ok(())
    }
}

impl ChunkList {
    /// The list of the pages of `pieces`, in chain order.
    pub(crate) fn new(mut pieces: Vec<PagedPiece>) -> Self {
        // every opened run keeps one per track: no room to grow is kept
        pieces.shrink_to_fit();
        Self {
            pieces,
            full: OnceLock::new(),
            summaries: Default::default(),
            indexes: Default::default(),
            ends: OnceLock::new(),
        }
    }

    /// Its pages' index for `kind`, made on first ask.
    fn index(&self, kind: usize) -> &PageIndex {
        let slot = self.indexes.get(kind).expect("a kind of Rows");
        slot.get_or_init(|| PageIndex::new(&self.pieces, kind))
    }

    /// Whether its whole list is read: a read of a range takes it from there.
    pub(super) fn is_listed(&self) -> bool {
        self.full.get().is_some()
    }

    /// Its summary levels listed with blocks, each with them by first item.
    fn listed_levels(&self) -> impl Iterator<Item = (u8, &Held<ChunkRef>)> {
        let listed = (0..=LEVEL_MAX).zip(&self.summaries).filter_map(|(l, s)| Some((l, s.get()?)));
        listed.filter(|(_, refs)| !refs.is_empty())
    }

    /// The paged pieces, in chain order.
    pub(super) fn pieces(&self) -> &[PagedPiece] {
        &self.pieces
    }

    /// The paged piece numbered `piece` in the reader ([ChunkRef::piece]).
    pub(super) fn piece(&self, piece: usize) -> Option<&PagedPiece> {
        self.pieces.get(self.position(piece)?)
    }

    /// The position among the paged pieces of the one numbered `piece` in the reader.
    pub(super) fn position(&self, piece: usize) -> Option<usize> {
        self.pieces.binary_search_by_key(&piece, |p| p.piece).ok()
    }

    /// The end of the items the rows of the last paged piece numbered up to `piece` name.
    pub(super) fn end_by(&self, piece: usize) -> Option<u64> {
        self.pieces.get(self.pieces.partition_point(|p| p.piece <= piece).checked_sub(1)?)?.end_item()
    }

    /// Append `pieces`, closed pieces a refresh found after those paged, in chain order: the whole list and the
    /// summary blocks are listed again on their next ask.
    pub(super) fn append(&mut self, pieces: Vec<PagedPiece>) {
        self.pieces.extend(pieces);
        self.ends = OnceLock::new();
        self.changed();
    }

    /// Let the pieces numbered below `piece` go, with their pages; the end of the items their rows name, None when
    /// none went.
    pub(super) fn drop_before(&mut self, piece: usize) -> Option<u64> {
        let n = self.pieces.partition_point(|p| p.piece < piece);
        let gone: Vec<PagedPiece> = self.pieces.drain(..n).collect();
        if gone.is_empty() {
            return None;
        }
        self.ends = OnceLock::new();
        self.changed();
        Some(gone.iter().filter_map(PagedPiece::end_item).max().unwrap_or(0))
    }

    /// Let the pieces `held` is not true of go, with their pages; whether one went.
    pub(super) fn retain_pieces(&mut self, held: impl Fn(usize) -> bool) -> bool {
        let before = self.pieces.len();
        self.pieces.retain(|p| held(p.piece));
        if self.pieces.len() == before {
            return false;
        }
        self.ends = OnceLock::new();
        self.changed();
        true
    }

    /// Whether no piece is paged.
    pub(super) fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The least first item its pieces' page rows name.
    pub(super) fn least_first(&self) -> Option<u64> {
        self.pieces.iter().filter_map(PagedPiece::least_first).min()
    }

    /// The whole list and the summary blocks listed again on their next ask: the pieces or the chunks held with them
    /// changed.
    pub(super) fn changed(&mut self) {
        self.full = OnceLock::new();
        self.summaries = Default::default();
        self.indexes = Default::default();
    }

    /// The chunks and summary blocks held with the pages only grew, from item `from` on: `chunks` and `summaries`
    /// (by level) hold them now. Each list listed already drops its blocks from `from` on and takes the held ones from
    /// there; one with a paged block there is listed again on its next ask. The blocks taken.
    pub(super) fn grew<'h>(
        &mut self,
        from: u64,
        chunks: Option<&'h Held<ChunkRef>>,
        summaries: impl Fn(u8) -> Option<&'h Held<ChunkRef>>,
    ) -> u64 {
        let pieces = &self.pieces;
        let paged = |piece: usize| pieces.binary_search_by_key(&piece, |p| p.piece).is_ok();
        let mut taken = 0;
        if let Some(full) = self.full.get_mut() {
            match retake(&mut full.chunks, from, chunks, paged) {
                Some(n) => taken += n,
                None => self.full = OnceLock::new(),
            }
        }
        for (level, slot) in (0..=LEVEL_MAX).zip(&mut self.summaries) {
            if let Some(list) = slot.get_mut() {
                match retake(list, from, summaries(level), paged) {
                    Some(n) => taken += n,
                    None => *slot = OnceLock::new(),
                }
            }
        }
        taken
    }
}

/// Drop the blocks of `list` from item `from` on and push those `held` has from there; None, `list` as it was, when a
/// block it drops is of a paged piece (`paged`). The blocks pushed.
fn retake(list: &mut Held<ChunkRef>, from: u64, held: Option<&Held<ChunkRef>>, paged: impl Fn(usize) -> bool) -> Option<u64> {
    let at = list.partition_point(|c| c.first_item < from);
    if list.iter_in(at..list.len()).any(|c| paged(c.piece)) {
        return None;
    }
    while list.len() > at {
        list.pop();
    }
    let Some(held) = held else { return Some(0) };
    let start = held.partition_point(|c| c.first_item < from);
    list.extend(held.iter_in(start..held.len()).copied());
    Some((held.len() - start) as u64)
}

/// A series track's whole list: its chunks by first item, as an open lists them.
#[derive(Debug, Clone)]
pub(crate) struct Full {
    pub chunks: Held<ChunkRef>,
}

/// Index pages read, by where they are (a reader's by [PageKey]), the least recently used let go past its budget.
#[derive(Debug)]
pub(crate) struct PageCache<K = PageKey> {
    bytes_max: usize,
    bytes: usize,
    clock: u64,
    pages: BTreeMap<K, (Arc<[IndexEntry]>, u64)>,
    by_use: BTreeMap<u64, K>,
}

/// A page of a [ChunkList]: its track id, its piece's number in the reader ([PagedPiece::piece]), the page's position
/// in it.
pub(crate) type PageKey = (u64, usize, usize);

/// A reader's [RangeScratch] taken for one read and given back when dropped: a read within a read finds it empty and
/// allocates its own.
pub(crate) struct Scratch<'a> {
    slot: &'a Mutex<RangeScratch>,
    held: RangeScratch,
}

impl<'a> Scratch<'a> {
    /// Take the lists `slot` keeps.
    pub(crate) fn take(slot: &'a Mutex<RangeScratch>) -> Self {
        let held = core::mem::take(&mut *slot.held("no panic holds the range scratch"));
        Self { slot, held }
    }
}

impl core::ops::Deref for Scratch<'_> {
    type Target = RangeScratch;
    fn deref(&self) -> &RangeScratch {
        &self.held
    }
}

impl core::ops::DerefMut for Scratch<'_> {
    fn deref_mut(&mut self) -> &mut RangeScratch {
        &mut self.held
    }
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        // a read within this one gave back lists of its own: keep the larger
        let mut kept = self.slot.held("no panic holds the range scratch");
        if kept.chunks.capacity() < self.held.chunks.capacity() {
            *kept = core::mem::take(&mut self.held);
        }
    }
}

/// The lists a read of a range of chunks ([ChainReader::chunks_in]) fills, kept by the reader to be reused.
#[derive(Debug, Default)]
pub(crate) struct RangeScratch {
    /// The chunks of the range, by first item
    pub chunks: Vec<ChunkRef>,
    /// The first items of the chunks found in the range's pages
    firsts: Vec<u64>,
    /// The pages read for the chunks of the range, as (paged piece, page), sorted
    pages: Vec<(usize, usize)>,
}

impl Default for PageCache {
    fn default() -> Self {
        Self::new(INDEX_PAGES_BYTES_DEFAULT)
    }
}

impl<K: Ord + Copy> PageCache<K> {
    pub(crate) fn new(bytes_max: usize) -> Self {
        Self {
            bytes_max,
            bytes: 0,
            clock: 0,
            pages: BTreeMap::new(),
            by_use: BTreeMap::new(),
        }
    }

    /// The page kept at `key`, now the most recently used.
    pub(crate) fn get(&mut self, key: K) -> Option<Arc<[IndexEntry]>> {
        let (entries, used) = self.pages.get_mut(&key)?;
        self.by_use.remove(used);
        self.clock += 1;
        *used = self.clock;
        self.by_use.insert(self.clock, key);
        Some(Arc::clone(entries))
    }

    /// Keep `entries` at `key`, letting the least recently used pages go past the budget; a page larger than the
    /// budget is not kept.
    pub(crate) fn put(&mut self, key: K, entries: Arc<[IndexEntry]>) {
        let bytes = page_bytes(&entries);
        if bytes > self.bytes_max || self.pages.contains_key(&key) {
            return;
        }
        while self.bytes + bytes > self.bytes_max {
            let Some((_, old)) = self.by_use.pop_first() else { break };
            if let Some((e, _)) = self.pages.remove(&old) {
                self.bytes -= page_bytes(&e);
            }
        }
        self.clock += 1;
        self.bytes += bytes;
        self.pages.insert(key, (entries, self.clock));
        self.by_use.insert(self.clock, key);
    }

    /// Let every page go, and keep at most `bytes_max` bytes from now on.
    fn reset(&mut self, bytes_max: usize) {
        *self = Self::new(bytes_max);
    }

    /// Bytes of the entries kept.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Let the pages at the keys of `keys` go.
    pub(crate) fn drop_in(&mut self, keys: impl core::ops::RangeBounds<K>) {
        let gone: Vec<K> = self.pages.range(keys).map(|(k, _)| *k).collect();
        for key in gone {
            if let Some((entries, used)) = self.pages.remove(&key) {
                self.bytes -= page_bytes(&entries);
                self.by_use.remove(&used);
            }
        }
    }
}

/// Bytes a page's entries take in memory.
fn page_bytes(entries: &[IndexEntry]) -> usize {
    entries.len().saturating_mul(size_of::<IndexEntry>())
}

/// The chunks `entries` of a chunk page of `pp` give a reader, as an open takes them.
pub(super) fn page_refs(pp: &PagedPiece, entries: &[IndexEntry], chunks: &mut Vec<ChunkRef>) {
    page_refs_kept(pp, entries, |_| true, chunks);
}

/// [page_refs] of those `keep` takes.
fn page_refs_kept(pp: &PagedPiece, entries: &[IndexEntry], keep: impl Fn(&ChunkRef) -> bool, chunks: &mut Vec<ChunkRef>) {
    let taken = entries.iter().filter(|e| pp.takes(e.number) && is_chunk(e.kind));
    chunks.extend(taken.map(|e| chunk_ref(pp.piece, pp.start, e)).filter(keep));
}

/// The damage of page `page` of piece `info` in source `source`, whose entries don't read: its entries' bytes, the
/// items its row says they hold.
fn page_damage(source: usize, info: &PieceInfo, page: &IndexPage) -> Damage {
    page_bytes_damage(source, info, page).with_ordinals(page.row.first_item.get(), page.row.end_item.get())
}

/// The bytes of page `page` of piece `info` of source `source` as damage: its entries, or the whole piece for a page
/// of entries a scan gave.
pub(super) fn page_bytes_damage(source: usize, info: &PieceInfo, page: &IndexPage) -> Damage {
    match page.span() {
        Some((at, len)) => Damage::new(source, info.start.saturating_add(at), len),
        None => Damage::new(source, info.start, info.end.saturating_sub(info.start)),
    }
}

/// The pages of `list` as (the key `key` gives its row, paged piece, page), in no order.
fn page_order(list: &ChunkList, key: impl Fn(&PageRow) -> u64) -> Vec<(u64, usize, usize)> {
    let pages = list
        .pieces
        .iter()
        .enumerate()
        .flat_map(|(n, p)| p.pages.iter().enumerate().map(move |(k, page)| (n, k, page)));
    pages.map(|(n, k, page)| (key(&page.row), n, k)).collect()
}

/// `chunks`, found in any order, as an open lists them: by first item, the first in chain order of those of one first
/// item kept.
fn listed(mut chunks: Vec<ChunkRef>) -> Vec<ChunkRef> {
    chunks.sort_by_key(|c| (c.first_item, c.piece, c.offset));
    super::one_per_first_item(&mut chunks, drop);
    chunks
}

impl<P: PieceSources> ChainReader<P> {
    /// Keep at most `bytes` bytes of the index pages read for ranges of items ([Self::chunks_in]); the pages kept so far
    /// go. [INDEX_PAGES_BYTES_DEFAULT] until set.
    ///
    /// # Panics
    ///
    /// When a panic left the page cache's lock poisoned.
    pub fn set_index_pages_bytes_max(&mut self, bytes: usize) {
        self.page_cache.get_mut().expect("no panic holds the page cache").reset(bytes);
    }

    /// Most bytes of index pages kept ([Self::set_index_pages_bytes_max]).
    pub(super) fn index_pages_bytes_max(&self) -> usize {
        self.page_cache.held("no panic holds the page cache").bytes_max
    }

    /// Bytes of the index pages kept for ranges of items ([Self::set_index_pages_bytes_max]).
    pub fn index_pages_bytes(&self) -> usize {
        self.page_cache.held("no panic holds the page cache").bytes()
    }

    /// The ids of the tracks with chunks or summary blocks listed or paged.
    pub(super) fn listed_track_ids(&self) -> BTreeSet<u64> {
        self.chunks.keys().chain(self.paged.keys()).copied().collect()
    }

    /// The entries of page `k` of `pp`, read from `src`; the damage it is where its bytes don't read.
    pub(super) fn read_page(&self, src: &P::Source, pp: &PagedPiece, k: usize) -> Result<Result<Arc<[IndexEntry]>, Damage>, StoreError> {
        self.read_index_page(src, pp, pp.pages.get(k).expect("k names a page of the piece"))
    }

    /// The entries of `page` of `pp`, read from `src`; the damage it is where its bytes don't read. One whose entries were found
    /// without them is noted as damage, and its entries given. Of a source whose index
    /// the process shares ([super::project_index]), a page read and checked once is taken as it was read.
    fn read_index_page(&self, src: &P::Source, pp: &PagedPiece, page: &IndexPage) -> Result<Result<Arc<[IndexEntry]>, Damage>, StoreError> {
        let info = self.piece_info(pp.piece).expect("a paged piece is a piece of this reader");
        let shared = self.shared_pages.get(&pp.source);
        match shared.map_or_else(
            || read_entries(src, info, page, self.marks()).map(Arc::from),
            |s| s.read(src, info, page, self.marks()),
        ) {
            Ok(e) => {
                if !is_sound(src, info, page).map_err(source_err)? {
                    self.page_without_bytes(page_damage(pp.source, info, page));
                }
                Ok(Ok(e))
            }
            // the source failing is no fact of the page: the read fails, and the next one reads it again
            Err(ReadError::Source(e)) => Err(source_err(e)),
            Err(_) => Ok(Err(page_damage(pp.source, info, page))),
        }
    }

    /// Note `d`, page `key` of a track's chunks whose entries don't read, among the damage the reader reports, and the
    /// page as bad: a series directory counted its chunks by its row reads it again ([Self::bad_pages]).
    pub(super) fn chunk_page_failed(&self, key: PageKey, d: Damage) {
        self.bad_pages.held("no panic holds the bad pages").insert(key);
        self.page_failed(d);
    }

    /// Pages of track `track`'s chunks found bad so far.
    pub(super) fn bad_pages(&self, track: TrackId) -> usize {
        let bad = self.bad_pages.held("no panic holds the bad pages");
        bad.range((track.0, 0, 0)..=(track.0, usize::MAX, usize::MAX)).count()
    }

    /// Note `d`, a page whose entries don't read, among the damage the reader reports.
    pub(super) fn page_failed(&self, d: Damage) {
        let mut late = self.late_damage.held("no panic holds the pages' damage");
        if !late.contains(&d) {
            late.push(d);
        }
    }

    /// Note `d`, a page whose entries were found without its bytes, among the indexes that don't read.
    pub(super) fn page_without_bytes(&self, d: Damage) {
        let mut late = self.late_indexes.held("no panic holds the indexes' damage");
        if !late.contains(&d) {
            late.push(d);
        }
    }

    /// The whole list of series track `track` paged in `list`, read on first ask: the chunks held for it and those of
    /// every page.
    fn full_list<'a>(&self, track: u64, list: &'a ChunkList) -> Result<&'a Full, StoreError> {
        if let Some(f) = list.full.get() {
            return Ok(f);
        }
        let mut chunks: Vec<ChunkRef> = self.chunks.get(&track).map(Held::to_vec).unwrap_or_default();
        let _asked = self.ask_pages(list.pieces.iter().flat_map(|pp| pp.pages.iter().map(move |page| (pp, page))));
        for pp in &list.pieces {
            let src = self.sources.open(pp.source)?;
            for k in 0..pp.pages.len() {
                match self.read_page(&src, pp, k)? {
                    Ok(e) => page_refs(pp, &e, &mut chunks),
                    Err(d) => self.page_failed(d),
                }
            }
        }
        self.work.listed(chunks.len() as u64);
        let full = Full { chunks: Held::from(listed(chunks)) };
        // two threads may read it at once: the first one kept, the same
        _ = list.full.set(full);
        Ok(list.full.get().expect("set just now, or by another thread"))
    }

    /// The chunks of track `track` by first item; a series track's paged chunks read on first ask, then kept.
    pub fn chunks(&self, track: TrackId) -> Result<&Held<ChunkRef>, StoreError> {
        static NONE: Held<ChunkRef> = Held::new();
        match self.paged.get(&track.0) {
            Some(list) => Ok(&self.full_list(track.0, list)?.chunks),
            None => Ok(self.chunks.get(&track.0).unwrap_or(&NONE)),
        }
    }

    /// The summary blocks of level `level` of a series track paged in `list`, by first item, listed on first ask as an
    /// open lists them: those held and those of each piece's pages of the level, of one first item and count the first
    /// in chain order, of one first item the fullest. No page of another level or of chunks is read.
    fn paged_summaries<'a>(&self, track: TrackId, list: &'a ChunkList, level: u8) -> Result<&'a Held<ChunkRef>, StoreError> {
        static NONE: Held<ChunkRef> = Held::new();
        let Some(slot) = list.summaries.get(usize::from(level)) else {
            return Ok(&NONE);
        };
        if let Some(held) = slot.get() {
            return Ok(held);
        }
        let mut all: Vec<ChunkRef> = self.summaries.get(&(track.0, level)).map(Held::to_vec).unwrap_or_default();
        let unread = list.pieces.iter().filter_map(|pp| Some((pp, pp.summaries.get(&level)?)));
        let unread = unread.filter(|(_, lp)| lp.blocks.get().is_none());
        let _asked = self.ask_pages(unread.flat_map(|(pp, lp)| lp.pages.iter().map(move |page| (pp, page))));
        for pp in &list.pieces {
            if let Some(lp) = pp.summaries.get(&level) {
                all.extend(self.level_blocks(pp, lp)?);
            }
        }
        self.work.listed(all.len() as u64);
        all.sort_by_key(|c| (c.piece, c.offset));
        keep_fullest(&mut all);
        // two threads may list them at once: the first one kept, the same
        _ = slot.set(Held::from(all));
        Ok(slot.get().expect("set just now, or by another thread"))
    }

    /// The summary blocks the pages `lp` of `pp` list, in page order, read on first ask and kept: a page that doesn't
    /// read gives none, which is damage.
    fn level_blocks<'a>(&self, pp: &PagedPiece, lp: &'a LevelPages) -> Result<&'a [ChunkRef], StoreError> {
        if let Some(b) = lp.blocks.get() {
            return Ok(b);
        }
        let _asked = self.ask_pages(lp.pages.iter().map(|page| (pp, page)));
        let src = self.sources.open(pp.source)?;
        let mut blocks = Vec::new();
        for page in lp.pages.iter() {
            match self.read_index_page(&src, pp, page)? {
                Ok(e) => {
                    let taken = e.iter().filter(|e| pp.takes(e.number) && e.kind == BlockKind::Summary);
                    blocks.extend(taken.map(|e| chunk_ref(pp.piece, pp.start, e)));
                }
                Err(d) => self.page_failed(d),
            }
        }
        _ = lp.blocks.set(blocks);
        Ok(lp.blocks.get().expect("set just now, or by another thread"))
    }

    /// The summary blocks of track `track` by level, each by first item, levels without blocks left out; a series
    /// track's paged ones listed per level on first ask ([Self::summary_refs]), all at once.
    pub(crate) fn summary_levels(&self, track: TrackId) -> Result<impl Iterator<Item = (u8, &Held<ChunkRef>)>, StoreError> {
        let list = self.paged.get(&track.0);
        if let Some(list) = list {
            let is_listed = |l: u8| list.summaries.get(usize::from(l)).is_none_or(|s| s.get().is_some());
            let _asked = (!(0..=LEVEL_MAX).all(is_listed)).then(|| self.ask_lists([track], Lists::Summaries));
            for l in 0..=LEVEL_MAX {
                self.paged_summaries(track, list, l)?;
            }
        }
        let held = list
            .is_none()
            .then(|| self.summaries.range((track.0, 0)..=(track.0, u8::MAX)).map(|((_, l), v)| (*l, v)));
        Ok(list.into_iter().flat_map(ChunkList::listed_levels).chain(held.into_iter().flatten()))
    }

    /// Ask another PC at once for the index pages of `tracks` that list `which`.
    pub(crate) fn ask_lists(&self, tracks: impl IntoIterator<Item = TrackId>, which: Lists) -> Together {
        let pieces = tracks.into_iter().filter_map(|t| self.paged.get(&t.0)).flat_map(|list| &list.pieces);
        self.ask_pages(pieces.flat_map(|pp| {
            let chunks = pp.pages.iter().filter(move |_| which == Lists::All);
            let unread = pp.summaries.values().filter(|lp| lp.blocks.get().is_none());
            chunks.chain(unread.flat_map(|lp| lp.pages.iter())).map(move |page| (pp, page))
        }))
    }

    /// The levels track `track` has summary blocks of, ascending: those held, and those a paged piece has pages of. No
    /// page is read: a level whose pages hold only other owners' blocks is among them.
    pub(super) fn summary_level_set(&self, track: TrackId) -> impl Iterator<Item = u8> {
        let held = self
            .summaries
            .range((track.0, 0)..=(track.0, u8::MAX))
            .filter(|(_, v)| !v.is_empty())
            .map(|((_, l), _)| *l);
        let pieces = self.paged.get(&track.0).map(|list| list.pieces.as_slice()).unwrap_or_default();
        let paged = pieces
            .iter()
            .flat_map(|pp| pp.summaries.iter().filter(|(_, lp)| !lp.pages.is_empty()).map(|(l, _)| *l));
        held.chain(paged).collect::<BTreeSet<u8>>().into_iter()
    }

    /// The summary blocks of level `level` of track `track` reaching into items `items`, by first item, as
    /// [Self::summary_refs] lists them: of a paged level not listed yet, only the pages whose rows reach into the
    /// items are read, and the level stays unlisted. None where the level is listed or not paged: [Self::summary_refs]
    /// gives it.
    pub(super) fn summary_refs_in(&self, track: TrackId, level: u8, items: &Range<u64>) -> Result<Option<Held<ChunkRef>>, StoreError> {
        let Some(list) = self.paged.get(&track.0) else { return Ok(None) };
        if list.summaries.get(usize::from(level)).is_none_or(|s| s.get().is_some()) {
            return Ok(None);
        }
        let reaches = |first: u64, end: u64| first < items.end && end > items.start;
        let held = self.summaries.get(&(track.0, level)).into_iter().flat_map(|h| h.iter());
        let mut all: Vec<ChunkRef> = held.filter(|c| reaches(c.first_item, c.end_item())).copied().collect();
        let unread = list.pieces.iter().filter_map(|pp| Some((pp, pp.summaries.get(&level)?)));
        let unread = unread.filter(|(_, lp)| lp.blocks.get().is_none());
        let unread = unread.flat_map(|(pp, lp)| lp.pages.iter().map(move |page| (pp, page)));
        let _asked = self.ask_pages(unread.filter(|(_, p)| reaches(p.row.first_item.get(), p.row.end_item.get())));
        for pp in &list.pieces {
            let Some(lp) = pp.summaries.get(&level) else { continue };
            if let Some(blocks) = lp.blocks.get() {
                all.extend(blocks.iter().filter(|c| reaches(c.first_item, c.end_item())));
                continue;
            }
            let pages = lp.pages.iter().filter(|p| reaches(p.row.first_item.get(), p.row.end_item.get()));
            let mut src = None;
            for page in pages {
                let src = match &src {
                    Some(s) => s,
                    None => src.insert(self.sources.open(pp.source)?),
                };
                match self.read_index_page(src, pp, page)? {
                    Ok(e) => {
                        let taken = e.iter().filter(|e| pp.takes(e.number) && e.kind == BlockKind::Summary);
                        all.extend(taken.map(|e| chunk_ref(pp.piece, pp.start, e)).filter(|c| reaches(c.first_item, c.end_item())));
                    }
                    Err(d) => self.page_failed(d),
                }
            }
        }
        all.sort_by_key(|c| (c.piece, c.offset));
        keep_fullest(&mut all);
        Ok(Some(Held::from(all)))
    }

    /// The chunks of track `track` held, those of its pages left out: [Self::chunks] lists both.
    pub(super) fn held_chunks(&self, track: TrackId) -> &Held<ChunkRef> {
        static NONE: Held<ChunkRef> = Held::new();
        self.chunks.get(&track.0).unwrap_or(&NONE)
    }

    /// Whether track `track` has chunks or summary blocks listed, or pages of them.
    pub(crate) fn has_chunks(&self, track: TrackId) -> bool {
        self.chunks.get(&track.0).is_some_and(|c| !c.is_empty()) || self.paged.contains_key(&track.0)
    }

    /// The first chunk of track `track` by first item, as [Self::chunks] lists it: of a series track's whole list not
    /// read yet, only the pages that may hold it are read.
    pub fn first_chunk(&self, track: TrackId) -> Result<Option<ChunkRef>, StoreError> {
        let Some(list) = self.paged.get(&track.0).filter(|l| l.full.get().is_none()) else {
            return Ok(self.chunks(track)?.first().copied());
        };
        let mut found: Vec<ChunkRef> = self.chunks.get(&track.0).and_then(Held::first).copied().into_iter().collect();
        // pages by the least first item their rows name: once past the least first item found, none holds a chunk
        // starting at or before it
        let mut order = page_order(list, |row| row.first_item.get());
        order.sort_unstable();
        for (first, n, k) in order {
            if found.iter().any(|c| c.first_item < first) {
                break;
            }
            found.extend(self.page_chunks(track.0, list, n, k)?);
        }
        Ok(listed(found).first().copied())
    }

    /// The last chunk of track `track` by first item, as [Self::chunks] lists it: of a series track's whole list not
    /// read yet, only the pages that may hold it are read.
    pub fn last_chunk(&self, track: TrackId) -> Result<Option<ChunkRef>, StoreError> {
        let Some(list) = self.paged.get(&track.0).filter(|l| l.full.get().is_none()) else {
            return Ok(self.chunks(track)?.last().copied());
        };
        let mut found: Vec<ChunkRef> = self.chunks.get(&track.0).and_then(Held::last).copied().into_iter().collect();
        // pages by the end their rows name, greatest first: once at or below the greatest first item found, none holds
        // a chunk starting at or after it
        let order = list.ends.get_or_init(|| {
            let mut order = page_order(list, |row| row.end_item.get());
            order.sort_unstable_by(|a, b| b.cmp(a));
            self.work.listed(order.len() as u64);
            order
        });
        for (end, n, k) in order {
            if found.iter().any(|c| c.first_item >= *end) {
                break;
            }
            found.extend(self.page_chunks(track.0, list, *n, *k)?);
        }
        Ok(listed(found).last().copied())
    }

    /// The summary blocks of track `track` at `level`, by first item; a series track's paged ones listed on first ask
    /// from the level's own pages.
    pub(super) fn summary_refs(&self, track: TrackId, level: u8) -> Result<&Held<ChunkRef>, StoreError> {
        static NONE: Held<ChunkRef> = Held::new();
        match self.paged.get(&track.0) {
            Some(list) => self.paged_summaries(track, list, level),
            None => Ok(self.summaries.get(&(track.0, level)).unwrap_or(&NONE)),
        }
    }

    /// The chunks of track `track` holding an item of `items`, by first item: those [Self::chunks] lists. A series
    /// track's whole list not read yet, the pages whose rows hold the range are read, through the reader's page cache.
    pub fn chunks_in(&self, track: TrackId, items: Range<u64>) -> Result<Vec<ChunkRef>, StoreError> {
        let mut scratch = RangeScratch::default();
        self.chunks_in_to(track, items, &mut scratch)?;
        Ok(scratch.chunks)
    }

    /// [Self::chunks_in] into `scratch.chunks`, `scratch`'s lists cleared and reused: a range of pages kept allocates
    /// nothing once they have grown to it.
    pub(super) fn chunks_in_to(&self, track: TrackId, items: Range<u64>, scratch: &mut RangeScratch) -> Result<(), StoreError> {
        self.chunks_where_to(track, Rows::Items { start: items.start, end: items.end }, scratch)
    }

    /// The chunk of track `track` holding item `ordinal`, of those [Self::chunks] lists: the first whose items reach
    /// past it, as [Self::chunks_where] finds them for that item. A warm read allocates nothing: a listed track's list
    /// is searched, a paged one's pages read into the lists the reader keeps.
    pub(super) fn chunk_holding(&self, track: TrackId, ordinal: u64) -> Result<Option<ChunkRef>, StoreError> {
        let holds = |c: &&ChunkRef| c.first_item <= ordinal && ordinal < c.end_item();
        if self.paged.get(&track.0).is_none_or(ChunkList::is_listed) {
            let all = self.chunks(track)?;
            return Ok(all.get(all.partition_point(|c| c.end_item() <= ordinal)).filter(holds).copied());
        }
        let mut scratch = Scratch::take(&self.range_scratch);
        self.chunks_where_to(track, Rows::Items { start: ordinal, end: ordinal.saturating_add(1) }, &mut scratch)?;
        Ok(scratch.chunks.first().filter(holds).copied())
    }

    /// The chunks of track `track` that `rows` takes, by first item, of those [Self::chunks] lists. A paged track's
    /// whole list not read yet, only the pages whose rows say they may hold one are read, found by an index of the
    /// rows' bounds, through the reader's page cache.
    pub(super) fn chunks_where(&self, track: TrackId, rows: Rows) -> Result<Vec<ChunkRef>, StoreError> {
        let mut scratch = RangeScratch::default();
        self.chunks_where_to(track, rows, &mut scratch)?;
        Ok(scratch.chunks)
    }

    /// [Self::chunks_where] into `scratch.chunks`, `scratch`'s lists cleared and reused: a read of pages kept allocates
    /// nothing once they have grown to it.
    fn chunks_where_to(&self, track: TrackId, rows: Rows, scratch: &mut RangeScratch) -> Result<(), StoreError> {
        let RangeScratch { chunks, firsts, pages } = scratch;
        chunks.clear();
        pages.clear();
        let list = match self.paged.get(&track.0) {
            Some(list) if !list.is_listed() => list,
            _ => {
                let all = self.chunks(track)?;
                let hi = match rows {
                    Rows::Items { end, .. } => all.partition_point(|c| c.first_item < end),
                    _ => all.len(),
                };
                chunks.extend(all.iter_in(0..hi).filter(|c| rows.chunk(c)));
                return Ok(());
            }
        };
        let Some(query) = rows.query() else { return Ok(()) };
        let read = |at, row: &PageRow| {
            let takes = rows.page(row);
            if takes {
                pages.push(at);
            }
            takes
        };
        self.paged_refs_to(track.0, list, (rows.kind(), query), (read, |c: &ChunkRef| rows.may_share_first(c)), chunks)?;
        pages.sort_unstable();
        // a chunk is listed only when no chunk before it in chain order has its first item: read the pages that may
        // hold one, of those not read yet
        firsts.clear();
        firsts.extend(chunks.iter().filter(|c| rows.chunk(c)).map(|c| c.first_item));
        firsts.sort_unstable();
        firsts.dedup();
        if let (Some(lo), Some(hi)) = (firsts.first().copied(), firsts.last().copied()) {
            let holds_first = |page, row: &PageRow| {
                let at = firsts.partition_point(|f| *f < row.first_item.get());
                firsts.get(at).is_some_and(|f| *f < row.end_item.get()) && pages.binary_search(&page).is_err()
            };
            let hull = Rows::Items { start: lo, end: hi.saturating_add(1) }.query().expect("a range of one item at least");
            let first = |c: &ChunkRef| firsts.binary_search(&c.first_item).is_ok();
            self.paged_refs_to(track.0, list, (0, hull), (holds_first, first), chunks)?;
        }
        chunks.retain(|c| firsts.binary_search(&c.first_item).is_ok());
        // unstable: chunks of one key are one chunk, listed twice
        chunks.sort_unstable_by_key(|c| (c.first_item, c.piece, c.offset));
        super::one_per_first_item(chunks, drop);
        chunks.retain(|c| rows.chunk(c));
        Ok(())
    }

    /// The chunk of track `track` that `other` takes among those of first item `first` in the track's pages, the
    /// pages whose rows hold that item read through the page cache: where the file holds a chunk a second time.
    pub(super) fn paged_other(
        &self,
        track: TrackId,
        first: u64,
        other: &dyn Fn(&ChunkRef) -> bool,
    ) -> Result<Option<ChunkRef>, StoreError> {
        let Some(list) = self.paged.get(&track.0) else { return Ok(None) };
        let rows = Rows::Items { start: first, end: first.saturating_add(1) };
        let Some(query) = rows.query() else { return Ok(None) };
        let mut found = Vec::new();
        self.paged_refs_to(
            track.0,
            list,
            (rows.kind(), query),
            (|_, row: &PageRow| rows.page(row), |c: &ChunkRef| c.first_item == first && other(c)),
            &mut found,
        )?;
        Ok(found.into_iter().find(|c| other(c)))
    }

    /// The chunks `keep` takes of `list` held for track `track` and in the pages `holds` takes, by (paged piece, page)
    /// and row, among those its index of kind `kind` finds for `query` ([PageIndex::each]), in any order, added to
    /// `chunks`.
    fn paged_refs_to(
        &self,
        track: u64,
        list: &ChunkList,
        (kind, query): (usize, (u64, u64)),
        (mut holds, keep): (impl FnMut((usize, usize), &PageRow) -> bool, impl Fn(&ChunkRef) -> bool),
        chunks: &mut Vec<ChunkRef>,
    ) -> Result<(), StoreError> {
        chunks.extend(self.chunks.get(&track).into_iter().flat_map(|held| held.iter_in(0..held.len())).filter(|c| keep(c)));
        let page_at = |n: usize, k: usize| {
            let page = list.pieces.get(n).and_then(|pp| Some((pp, pp.pages.get(k)?)));
            page.expect("the index names pages of the list")
        };
        if !self.may_be_away() {
            return list.index(kind).each(query, |n, k| {
                if holds((n, k), &page_at(n, k).1.row) {
                    self.page_chunks_to(track, list, (n, k), &keep, chunks)?;
                }
                Ok(())
            });
        }
        let mut pages = Vec::new();
        list.index(kind).each(query, |n, k| {
            if holds((n, k), &page_at(n, k).1.row) {
                pages.push((n, k));
            }
            Ok::<(), StoreError>(())
        })?;
        let _asked = self.ask_pages(pages.iter().map(|(n, k)| page_at(*n, *k)));
        for at in pages {
            self.page_chunks_to(track, list, at, &keep, chunks)?;
        }
        Ok(())
    }

    /// The chunks of paged piece `n` of `list`, of track `track`, by first item, the first in file order of one first
    /// item kept: every page read through the page cache, a page that doesn't read giving none.
    pub(super) fn piece_chunks(&self, track: u64, list: &ChunkList, n: usize) -> Result<Vec<ChunkRef>, StoreError> {
        let pp = list.pieces.get(n).expect("n names a paged piece of the list");
        let mut chunks = Vec::new();
        let _asked = self.ask_pages(pp.pages.iter().map(|page| (pp, page)));
        for k in 0..pp.pages.len() {
            chunks.extend(self.page_chunks(track, list, n, k)?);
        }
        Ok(listed(chunks))
    }

    /// The chunks page `k` of paged piece `n` of `list`, of track `track`, gives the reader, through its page cache:
    /// none when the page doesn't read, which is damage.
    pub(super) fn page_chunks(&self, track: u64, list: &ChunkList, n: usize, k: usize) -> Result<Vec<ChunkRef>, StoreError> {
        let mut chunks = Vec::new();
        self.page_chunks_to(track, list, (n, k), &|_| true, &mut chunks)?;
        Ok(chunks)
    }

    /// [Self::page_chunks] of page `k` of piece `n` that `keep` takes, added to `chunks`: the page's damage when it
    /// doesn't read.
    pub(super) fn page_chunks_to(
        &self,
        track: u64,
        list: &ChunkList,
        (n, k): (usize, usize),
        keep: &dyn Fn(&ChunkRef) -> bool,
        chunks: &mut Vec<ChunkRef>,
    ) -> Result<Option<Damage>, StoreError> {
        let pp = list.pieces.get(n).expect("n names a paged piece of the list");
        let key = (track, pp.piece, k);
        let kept = self.page_cache.held("no panic holds the page cache").get(key);
        let entries = if let Some(e) = kept {
            e
        } else {
            let src = self.sources.open(pp.source)?;
            match self.read_page(&src, pp, k)? {
                Ok(e) => {
                    self.page_cache.held("no panic holds the page cache").put(key, Arc::clone(&e));
                    e
                }
                Err(d) => {
                    self.chunk_page_failed(key, d);
                    return Ok(Some(d));
                }
            }
        };
        page_refs_kept(pp, &entries, keep, chunks);
        Ok(None)
    }

    /// The damage page `k` of paged piece numbered `piece` of track `track`'s list gives when it doesn't read.
    pub(super) fn page_damage(&self, track: u64, piece: usize, k: usize) -> Option<Damage> {
        let pp = self.paged.get(&track)?.piece(piece)?;
        Some(page_damage(pp.source, self.piece_info(pp.piece)?, pp.pages.get(k)?))
    }
}

impl PageCache {
    /// Keep only the pages of the pieces `held` is true of: a refresh dropped the others.
    pub(super) fn retain_pieces(&mut self, held: impl Fn(usize) -> bool) {
        let gone: Vec<PageKey> = self.pages.keys().filter(|(_, p, _)| !held(*p)).copied().collect();
        for key in gone {
            if let Some((entries, used)) = self.pages.remove(&key) {
                self.bytes -= page_bytes(&entries);
                self.by_use.remove(&used);
            }
        }
    }
}
