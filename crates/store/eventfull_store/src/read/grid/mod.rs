//! Reads of grid tracks: series with fixed axes beside time (ww_tape's grids), read by tile.
//!
//! A grid's chunks each hold one tile, a box of cells of the fixed axes over a run of time steps, and its tiles share
//! item numbers: a grid stays out of the chain's lists of chunks and summary blocks, which a series reads by first
//! item ([Described::lists_chunks](crate::describe::Described::lists_chunks)). A reader lists a grid's chunks, its
//! space overview chunks and its tiles' summary blocks through ww_tape's index of each piece into a [GridIndex]. A
//! refresh that adds to the grid lists on from the piece listed last: the index grows by what was added, its lists
//! shared with the copies a view holds. [ChainReader::grid_cells] reads the cells of a box over a range of ticks,
//! as written or at an overview level; [ChainReader::grid_nodes] reads each tile's summary nodes at a level, for a
//! view zoomed out in time. Both find their blocks by binary search per tile: the cost of a read follows the blocks
//! it returns, not the length of the track.
//!
//! What a read finds of a block is kept as its verdict ([crate::verdicts]), by its tile: a block found bad is bad for
//! every reader, and [ChainReader::explain_grid] names it.
//!
//! A grid written in this process shows its open time steps too ([RunReader::set_open_series](super::RunReader)): the
//! index takes them in past the tiles' chunks, and a read of cells hands them out ([open]).

mod explain;
mod flags;
mod open;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::SeriesGrid;
use ww_tape::chunk::ColumnKind;
use ww_tape::index::StretchRow;
use ww_tape::samples::{SampleShape, Samples};
use ww_tape::{
    BlockKind, FixedAxisOwned, IndexEntry, ItemNum, ItemsOwned, Magnitude, Overview, Ratio64, Sample, TapeReader, TileBox, TileCoords,
    TileLayout, TrackDefOwned, TrackKindOwned, TypeRefOwned,
};
use ww_tape_summary::{SeriesNode, SeriesSummarySpec, Summary};

use super::segmented::Segmented;
use super::series_summaries::node_shift;
use super::{ChainReader, ChunkBlock, ChunkRef, ReadMode, chunk_ref, read_err};
use crate::error::{CodecError, Refused, StoreError};
use crate::grid_writer::GridValue;
use crate::held_bytes::{of_map_with, shared};
use crate::open_series::OpenSeries;
use crate::sources::PieceSources;
use crate::verdicts::{Answer, TileBlocks, Verdict, VerdictCell};

/// What a grid track's definition says of its cells: the fixed axes, their tiles, the time step and the values.
#[derive(Debug, Clone, PartialEq)]
pub struct GridShape {
    /// The fixed axes in definition order, the last one fastest in a time step's cells.
    pub axes: Vec<FixedAxisOwned>,
    /// The tiles of the fixed axes as written; [TileLayout::overview] gives those of each space overview level.
    pub layout: TileLayout,
    /// Ticks of the track's clock from one time step to the next.
    pub period: Ratio64,
    /// What a stored value is worth in the unit of the track's items.
    pub scale: Magnitude,
    /// The unit of the track's items: decibels for a spectrogram's levels; None for a plain number.
    pub unit: Option<TypeRefOwned>,
    /// The values of one cell: the element and the channels.
    pub shape: SampleShape,
    /// The summaries the writer keeps of each tile; None when it keeps none.
    pub summaries: Option<SeriesSummarySpec>,
    /// Values in one cell: each channel, a complex value as its two parts.
    pub lanes: usize,
}

impl GridShape {
    /// The shape of track `def`; None for a track that is not a grid of numbers, or whose axes have no tile layout.
    pub fn of(def: &TrackDefOwned) -> Option<Self> {
        let (TrackKindOwned::Series(s), ItemsOwned::Numbers { element, unit }) = (&def.kind, &def.items) else {
            return None;
        };
        if s.axes.is_empty() {
            return None;
        }
        let extents: Vec<(u32, u32)> = s.axes.iter().map(|a| (a.extent.0, a.tile_extent.0)).collect();
        let bit = |i: usize| u32::try_from(i).ok().and_then(|i| 1u32.checked_shl(i)).unwrap_or(0);
        let downsample = s.axes.iter().enumerate().filter(|(_, a)| a.downsample).fold(0u32, |m, (i, _)| m | bit(i));
        let layout = TileLayout::new(&extents).ok()?.with_downsample(downsample);
        let shape = SampleShape::new(*element, s.channels.0);
        Some(Self {
            axes: s.axes.clone(),
            layout,
            period: s.period,
            scale: s.scale,
            unit: unit.clone(),
            shape,
            summaries: s.summaries,
            lanes: usize::try_from(shape.lanes()?).ok()?,
        })
    }
}

/// A stretch of time steps one chunk of a grid's first tile holds, or its writer holds open past them, and where they
/// lie in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridStretch {
    /// The first time step's item number.
    pub first_item: u64,
    /// Time steps, 1 and up.
    pub count: u64,
    /// The tick of the first time step and of the last.
    pub first_tick: i64,
    pub last_tick: i64,
    /// The time grid its steps lie on: each step's tick, exact.
    pub grid: SeriesGrid,
}

impl GridStretch {
    /// The tick of time step `item` of the stretch, `period` ticks a step, rounded down as the writer rounds it; None
    /// for an item outside it.
    pub fn tick_of(&self, period: Ratio64, item: u64) -> Option<i64> {
        item.checked_sub(self.first_item).filter(|k| *k < self.count)?;
        self.grid.tick(period, ItemNum::new(item))
    }

    /// The last time step of the stretch whose tick is at or before `tick`, `period` ticks a step; None before its
    /// first.
    pub fn item_at(&self, period: Ratio64, tick: i64) -> Option<u64> {
        if tick < self.first_tick {
            return None;
        }
        // the last step k from the grid's start with floor(k * n / d) <= tick - grid_tick
        let (n, d) = (i128::from(period.num), i128::from(period.den));
        let after = i128::from(tick) - i128::from(self.grid.grid_tick);
        let k = ((after + 1) * d - 1).checked_div(n)?;
        let item = i128::from(self.grid.grid_index) + k;
        let last = self.first_item.saturating_add(self.count.saturating_sub(1));
        Some(u64::try_from(item).ok()?.clamp(self.first_item, last))
    }
}

/// A block of a grid's tile: its chunk or summary block and the tile's coordinates.
#[derive(Debug, Clone, Copy)]
struct TileRef {
    chunk: ChunkRef,
    tile: TileCoords,
}

/// The blocks of one kind and level of a grid, by tile number, each tile's in order of first item.
type ByTile = BTreeMap<u128, Segmented<TileRef>>;

/// Bytes of the blocks a [GridIndex] lists, counted as they are taken and let go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct GridBytes {
    /// Chunks of the cells as written
    pub cells: u64,
    /// Summary levels: the space overviews' chunks and the tiles' summary blocks
    pub summaries: u64,
}

/// The bytes of blocks `blocks`.
fn bytes_of<'a>(blocks: impl IntoIterator<Item = &'a TileRef>) -> u64 {
    blocks.into_iter().map(|b| u64::from(b.chunk.len)).sum()
}

/// Blocks of one kind and level listed of some pieces, by tile number, before a [GridIndex] takes them.
type Listing = BTreeMap<u128, Vec<TileRef>>;

/// The order a tile's blocks are kept in.
fn block_order(b: &TileRef) -> (u64, usize, u64) {
    (b.chunk.first_item, b.chunk.piece, b.chunk.offset)
}

/// Blocks and time grids listed of some pieces, before a [GridIndex] takes them.
#[derive(Debug, Default)]
struct Listed {
    /// Chunks by overview level
    chunks: Vec<Listing>,
    summaries: BTreeMap<u8, Listing>,
    /// Time grids, each with its piece
    rows: Vec<(usize, StretchRow)>,
}

/// How a [GridIndex] was listed, for a refresh to list on from: in each list, a piece's blocks come after those of
/// the pieces before it.
#[derive(Debug, Clone, Default)]
struct ListedOn {
    /// The time grids each piece gave, in piece order
    rows: VecDeque<(usize, usize)>,
}

/// Blocks of a grid track a refresh took, for its kept index to list on the next ask.
#[derive(Debug, Default)]
pub(super) struct GridAdded {
    /// Blocks a walk read or a piece's entries listed, in chain order
    pub blocks: Vec<GridBlock>,
    /// Pieces whose final index pages the track's lists: listed by their index
    pub pieces: BTreeSet<usize>,
}

/// Blocks a kept grid index takes on before it is listed whole again instead.
const GRID_ADDED_MAX: usize = 1 << 16;

/// A block of a grid track a refresh took.
#[derive(Debug, Clone, Copy)]
pub(super) struct GridBlock {
    /// The piece, by number in the reader, and the byte of its source it starts at
    pub piece: usize,
    pub start: u64,
    pub entry: IndexEntry,
    /// The tile and the time grid a chunk's head states, when the walk read it
    pub head: Option<(TileCoords, Option<SeriesGrid>)>,
}

/// A grid index a reader keeps: current, or listed before a refresh added the blocks beside it.
#[derive(Debug)]
pub(super) enum GridKept {
    Current(Arc<GridIndex>),
    Stale(Arc<GridIndex>, GridAdded),
}

impl GridKept {
    /// About how many bytes the index takes.
    pub(super) fn held_bytes(&self) -> usize {
        let (Self::Current(index) | Self::Stale(index, _)) = self;
        let of_tiles = |tiles: &ByTile| of_map_with(tiles, Segmented::held_bytes);
        let blocks = index.chunks.iter().map(of_tiles).sum::<usize>() + of_map_with(&index.summaries, of_tiles);
        shared::<GridIndex>(blocks + index.stretches.held_bytes() + index.grids.held_bytes())
    }
}

/// A grid track's blocks as the index of each piece lists them, kept by a reader and listed on after a refresh
/// ([ChainReader::grid_index]).
#[derive(Debug)]
pub struct GridIndex {
    track: TrackId,
    /// The track's number in the reader's files: the chunks of another run's grid of the same identity have another
    number: u32,
    shape: GridShape,
    /// Chunks by overview level, 0 the cells as written
    chunks: Vec<ByTile>,
    /// Summary blocks by level
    summaries: BTreeMap<u8, ByTile>,
    /// Bytes of the blocks listed
    bytes: GridBytes,
    /// The time steps by the chunks of the first tile as written, in order, each with its chunk's piece
    stretches: Segmented<(GridStretch, usize)>,
    /// The time grids of its steps as each piece states them, by first item
    grids: Segmented<StretchRow>,
    /// Sources whose index didn't list the grid's blocks, with why: their blocks are not read
    unlisted: Arc<[(usize, StoreError)]>,
    /// The open time steps its writer in this process holds, as the reader was given them
    open: Option<open::OpenSteps>,
    /// How it was listed; None when the next refresh lists the grid again whole
    on: Option<ListedOn>,
}

impl GridIndex {
    /// Bytes of the blocks it lists.
    pub(super) fn bytes(&self) -> GridBytes {
        self.bytes
    }

    /// Chunks of the cells as written, every tile's.
    pub fn chunk_count(&self) -> usize {
        self.chunks.first().map_or(0, |tiles| tiles.values().map(Segmented::len).sum())
    }

    /// The chunks of the cells as written, each with its tile and its first time step, tile by tile and each tile's in
    /// order of time.
    pub fn cell_chunks(&self) -> impl Iterator<Item = (TileCoords, &ChunkRef)> {
        self.chunks
            .first()
            .into_iter()
            .flat_map(BTreeMap::values)
            .flat_map(|tile| tile.iter_from(0).map(|b| (b.tile, &b.chunk)))
    }

    /// The grid's shape.
    pub fn shape(&self) -> &GridShape {
        &self.shape
    }

    /// The time steps the grid holds, in stretches of one chunk each, the open ones last, in item order.
    pub fn stretches(&self) -> impl Iterator<Item = &GridStretch> {
        self.stretches.iter_from(0).map(|(s, _)| s).chain(self.open_stretch())
    }

    /// The open time steps past the chunks of the first tile.
    fn open_stretch(&self) -> Option<&GridStretch> {
        self.open.as_ref()?.past()
    }

    fn first_stretch(&self) -> Option<&GridStretch> {
        self.stretches.get(0).map(|(s, _)| s).or_else(|| self.open_stretch())
    }

    fn last_stretch(&self) -> Option<&GridStretch> {
        self.open_stretch().or_else(|| self.stretches.last().map(|(s, _)| s))
    }

    /// Whether its open time steps are those of `open`.
    fn is_with(&self, open: Option<&OpenSeries>) -> bool {
        match (&self.open, open) {
            (None, None) => true,
            (Some(kept), Some(now)) => kept.is_of(now),
            _ => false,
        }
    }

    /// Take `open` for its open time steps.
    fn set_open(&mut self, open: Option<&OpenSeries>) {
        let end = self.stretches.last().map_or(0, |(s, _)| s.first_item.saturating_add(s.count));
        self.open = open.and_then(|o| open::OpenSteps::new(o.clone(), self.shape.period, end));
    }

    /// The time steps the grid holds: from the first stretch's first item to the end of the last one's.
    pub fn items(&self) -> Range<u64> {
        let first = self.first_stretch().map_or(0, |s| s.first_item);
        let end = self.last_stretch().map_or(first, |s| s.first_item.saturating_add(s.count));
        first..end
    }

    /// Past the last sealed time step; 0 with none sealed.
    pub(crate) fn sealed_end(&self) -> u64 {
        self.stretches.last().map_or(0, |(s, _)| s.first_item.saturating_add(s.count))
    }

    /// The ticks the grid's time steps start at, from the first to the last; None for a grid without one.
    pub fn ticks(&self) -> Option<(i64, i64)> {
        Some((self.first_stretch()?.first_tick, self.last_stretch()?.last_tick))
    }

    /// The tick of time step `item`; None for one the grid doesn't hold.
    pub fn tick_of(&self, item: u64) -> Option<i64> {
        let i = self.stretches.partition_point(|(s, _)| s.first_item.saturating_add(s.count) <= item);
        let stretch = self.stretches.get(i).map(|(s, _)| s).or_else(|| self.open_stretch())?;
        stretch.tick_of(self.shape.period, item)
    }

    /// The time step that starts last at or before `tick`; None before the first.
    pub fn item_at(&self, tick: i64) -> Option<u64> {
        if let Some(open) = self.open_stretch().filter(|s| s.first_tick <= tick) {
            return open.item_at(self.shape.period, tick);
        }
        let i = self.stretches.partition_point(|(s, _)| s.first_tick <= tick).checked_sub(1)?;
        self.stretches.get(i)?.0.item_at(self.shape.period, tick)
    }

    /// The overview levels the grid has cells of, in chunks or open, 0 the cells as written, in order.
    pub fn levels(&self) -> impl Iterator<Item = u8> + '_ {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| self.open.is_some() || !c.is_empty())
            .filter_map(|(l, _)| u8::try_from(l).ok())
    }

    /// The summary levels the grid's tiles have blocks of, each with the log2 of the time steps a node of it holds.
    pub fn summary_levels(&self) -> impl Iterator<Item = (u8, u8)> + '_ {
        let base = self.shape.summaries.map(|s| s.base_shift);
        self.summaries.keys().filter_map(move |l| Some((*l, node_shift(base?, *l)?)))
    }

    /// The end of the time steps each tile holds in its blocks of kind and level `of`, cells held open too, from the
    /// grid's first step: a
    /// read of steps before it meets each tile's blocks of them (TL-231). The grid's first step while a tile has none.
    pub fn whole_end(&self, of: GridBlocks) -> u64 {
        let end = self.placed_end(of);
        match (&self.open, of) {
            (Some(open), GridBlocks::Cells(_)) => open.end_from(end),
            _ => end,
        }
    }

    /// [Self::whole_end] of the blocks alone.
    fn placed_end(&self, of: GridBlocks) -> u64 {
        let (blocks, layout) = match of {
            GridBlocks::Cells(level) => (self.chunks.get(usize::from(level)), self.shape.layout.overview(level)),
            GridBlocks::Nodes(level) => (self.summaries.get(&level), Some(self.shape.layout)),
        };
        let first = self.items().start;
        let (Some(blocks), Some(layout)) = (blocks, layout) else {
            return first;
        };
        let tiles = layout.tiles().iter().map(|t| u64::from(*t)).product::<u64>();
        if u64::try_from(blocks.len()).map_or(true, |n| n < tiles) {
            return first;
        }
        blocks
            .values()
            .map(|list| list.last().map_or(first, |b| b.chunk.first_item.saturating_add(b.chunk.count)))
            .min()
            .unwrap_or(first)
    }

    /// The blocks of kind and level `of` of the tiles in the box `cells` (as written) whose time steps meet the ticks
    /// `time`: those a read of them visits, a tile's open steps as one, counted from the index alone (TL-231).
    pub fn blocks_meeting(&self, of: GridBlocks, time: Range<i64>, cells: &[Range<u32>]) -> usize {
        let blocks = match of {
            GridBlocks::Cells(level) => self.chunks.get(usize::from(level)),
            GridBlocks::Nodes(level) => self.summaries.get(&level),
        };
        let (Some(blocks), Some(tiles)) = (blocks, self.shape.layout.tile_box(cells)) else {
            return 0;
        };
        let open = match of {
            GridBlocks::Cells(level) => self.open_blocks(&tiles, level, &time),
            GridBlocks::Nodes(_) => 0,
        };
        Self::meeting(blocks, &tiles, &time).count() + open
    }

    /// Sources whose index didn't list the grid's blocks, with why: what they hold is not read.
    pub fn unlisted(&self) -> &[(usize, StoreError)] {
        &self.unlisted
    }

    /// The tiles of `blocks` whose tile lies in `tiles`, each with its blocks that meet the ticks `time`.
    fn meeting<'a>(blocks: &'a ByTile, tiles: &'a TileBox, time: &'a Range<i64>) -> impl Iterator<Item = &'a TileRef> + 'a {
        blocks.iter().filter(|(n, _)| tiles.holds(**n)).flat_map(move |(_, list)| {
            // a tile's blocks follow in time: those before the range end before it
            let from = list.partition_point(|b| b.chunk.last_tick < time.start);
            list.iter_from(from).take_while(move |b| b.chunk.first_tick < time.end)
        })
    }
}

/// A kind and level of a grid's blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridBlocks {
    /// Chunks of an overview level, 0 the cells as written.
    Cells(u8),
    /// Summary blocks of a level.
    Nodes(u8),
}

/// The values of one chunk of a grid's tile.
#[derive(Debug, Clone, Copy)]
pub enum GridValues<'a, T> {
    /// The cells as written: per time step, the tile's cells row-major, each cell's channels interleaved.
    Cells(&'a [T]),
    /// A space overview's cells, laid out as [Self::Cells]: the least, the greatest and the mean of the cells as
    /// written that each covers.
    Overview { min: &'a [T], max: &'a [T], mean: &'a [T] },
}

/// One chunk of a grid's tile, or the open time steps past its chunks, as [ChainReader::grid_cells] hands it out.
#[derive(Debug, Clone, Copy)]
pub struct GridCells<'a, T> {
    /// The tile's coordinates.
    pub tile: TileCoords,
    /// The overview level, 0 for the cells as written.
    pub level: u8,
    /// The cells of the tile along each fixed axis, at the level.
    pub cells: &'a [Range<u32>],
    /// The first time step's item number, and the time steps.
    pub first_item: u64,
    pub count: u64,
    /// The tick of the first time step and of the last.
    pub first_tick: i64,
    pub last_tick: i64,
    /// The values.
    pub values: GridValues<'a, T>,
    /// A salvage took the chunk: its values may be wrong.
    pub suspect: bool,
}

/// One summary node of a grid's tile, as [ChainReader::grid_nodes] hands it out.
#[derive(Debug, Clone, Copy)]
pub struct GridNode<'a> {
    /// The tile's coordinates.
    pub tile: TileCoords,
    /// The cells of the tile along each fixed axis.
    pub cells: &'a [Range<u32>],
    /// The node's first time step and its time steps: fewer than a whole node's at either end of a stretch.
    pub first_item: u64,
    pub items: u64,
    /// The statistics of each channel over the tile's cells and the node's time steps.
    pub stats: &'a SeriesNode,
}

/// What a read of a grid's blocks did.
#[derive(Debug, Default)]
pub struct GridVisit {
    /// Blocks read and handed out.
    pub blocks: usize,
    /// Blocks that met the read but didn't read: their tiles' time steps are missing from it.
    pub unread: usize,
    /// Why the first of them didn't read.
    pub first_unread: Option<StoreError>,
}

impl GridVisit {
    /// Count block a read passed over, for `why`.
    fn passed(&mut self, why: StoreError) {
        self.unread += 1;
        self.first_unread.get_or_insert(why);
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// The blocks of grid track `track`, listed by the index of each piece and kept: a refresh's blocks are listed on
    /// the next ask, past those kept, and the open time steps the reader was given are taken in. Refuses a track the chain doesn't hold and one that is not a grid
    /// ([Refused::WrongKind]).
    pub fn grid_index(&self, track: TrackId) -> Result<Arc<GridIndex>, StoreError> {
        let open = self.open.get(&track);
        let kept = {
            let mut grids = self.grids.held("no panic holds the grid indexes");
            if let Some(GridKept::Current(kept)) = grids.get(&track)
                && kept.is_with(open)
            {
                return Ok(Arc::clone(kept));
            }
            grids.remove(&track)
        };
        let on = match kept {
            Some(GridKept::Current(kept)) => Some(Arc::try_unwrap(kept).unwrap_or_else(|k| k.copy())),
            Some(GridKept::Stale(kept, added)) => self.list_grid_on(kept, added),
            None => None,
        };
        let mut index = match on {
            Some(index) => index,
            None => self.make_grid_index(track)?,
        };
        index.set_open(open);
        let made = Arc::new(index);
        self.grids
            .held("no panic holds the grid indexes")
            .insert(track, GridKept::Current(Arc::clone(&made)));
        Ok(made)
    }

    /// Keep the grid blocks a refresh took, `added` by track, beside the kept indexes of their tracks; with `dropped`,
    /// the reader dropped its first pieces: every kept index lets go of their blocks on its next ask.
    pub(super) fn grids_added(&mut self, added: BTreeMap<u64, GridAdded>, dropped: bool) {
        let grids = self.grids.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner);
        for (track, mut new) in added {
            let Some(kept) = grids.remove(&TrackId(track)) else { continue };
            let (index, mut all) = match kept {
                GridKept::Current(index) => (index, GridAdded::default()),
                GridKept::Stale(index, all) => (index, all),
            };
            all.blocks.append(&mut new.blocks);
            all.pieces.append(&mut new.pieces);
            if all.blocks.len() <= GRID_ADDED_MAX {
                grids.insert(TrackId(track), GridKept::Stale(index, all));
            }
        }
        if dropped {
            for kept in grids.values_mut() {
                if let GridKept::Current(index) = kept {
                    *kept = GridKept::Stale(Arc::clone(index), GridAdded::default());
                }
            }
        }
    }

    /// [Self::grid_index], made from the pieces the reader holds.
    fn make_grid_index(&self, track: TrackId) -> Result<GridIndex, StoreError> {
        let def = self
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        let shape = GridShape::of(def).ok_or(StoreError::Refused(Refused::WrongKind { number: def.number.get() }))?;
        let mut index = GridIndex {
            track,
            number: def.number.get(),
            chunks: vec![ByTile::new(); usize::from(shape.layout.overview_levels()) + 1],
            summaries: BTreeMap::new(),
            bytes: GridBytes::default(),
            stretches: Segmented::default(),
            grids: Segmented::default(),
            unlisted: Arc::default(),
            open: None,
            on: None,
            shape,
        };
        let mut listed = index.listing();
        let mut by_source: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (number, at) in self.pieces.numbered() {
            by_source.entry(at.source).or_default().push(number);
        }
        let mut unlisted = Vec::new();
        for (source, pieces) in by_source {
            if let Err(e) = self.list_grid_pieces(&index, source, &pieces, &mut listed) {
                unlisted.push((source, e));
            }
        }
        self.count_grid(&listed);
        index.take(listed);
        if !unlisted.is_empty() {
            index.on = None;
        }
        if self.pieces.first() > 0 {
            self.drop_grid_verdicts(&index);
        }
        index.unlisted = unlisted.into();
        Ok(index)
    }

    /// Grid index `kept` with the blocks `added` past those it holds, its blocks of the pieces the reader dropped let
    /// go; None where it can't be: the grid is then listed whole.
    fn list_grid_on(&self, kept: Arc<GridIndex>, added: GridAdded) -> Option<GridIndex> {
        kept.on.as_ref()?;
        let mut index = Arc::try_unwrap(kept).unwrap_or_else(|k| k.copy());
        let before = index.items().start;
        index.unlist(self.pieces.first());
        let mut listed = index.listing();
        let mut by_source: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for number in &added.pieces {
            by_source.entry(self.pieces.get(*number)?.source).or_default().push(*number);
        }
        for (source, pieces) in by_source {
            self.list_grid_pieces(&index, source, &pieces, &mut listed).ok()?;
        }
        let blocks = added
            .blocks
            .into_iter()
            .filter(|b| !added.pieces.contains(&b.piece) && b.piece >= self.pieces.first());
        self.list_grid_blocks(&index, blocks, &mut listed).ok()?;
        self.count_grid(&listed);
        let ordered = index.take(listed);
        if ordered && index.items().start > before {
            self.drop_grid_verdicts(&index);
        }
        ordered.then_some(index)
    }

    /// Let go of the verdicts of the blocks of `index`'s grid before the first time step it holds.
    fn drop_grid_verdicts(&self, index: &GridIndex) {
        self.verdicts.drop_tiles_below(self.run, self.generation, index.track, index.items().start);
    }

    /// Count the blocks and time grids `listed`.
    fn count_grid(&self, listed: &Listed) {
        let blocks = listed
            .chunks
            .iter()
            .chain(listed.summaries.values())
            .flat_map(BTreeMap::values)
            .map(Vec::len)
            .sum::<usize>();
        self.work.grid_listed(u64::try_from(blocks + listed.rows.len()).expect("a count fits 64 bits"));
    }

    /// List the blocks and time grids of the grid of `index` in pieces `pieces` (numbers in the reader) of source
    /// `source` by their index into `listed`: of the piece being walked, those the reader took.
    fn list_grid_pieces(&self, index: &GridIndex, source: usize, pieces: &[usize], listed: &mut Listed) -> Result<(), StoreError> {
        let src = self.sources.open(source)?;
        let t = TapeReader::open(&*src).map_err(read_err)?;
        for number in pieces {
            let at = self.pieces.get(*number).expect("pieces name pieces of this reader");
            let start = self
                .infos
                .get(source)
                .and_then(|p| p.get(at.piece))
                .expect("pieces name pieces of this reader")
                .start;
            // the writer may have written on since the reader's last refresh: what it took ends where the walk is
            let end = self.walk_end(*number).map(|at| at.saturating_sub(start));
            index.list_piece(&t, (*number, at.piece, start), end, listed)?;
        }
        Ok(())
    }

    /// List `blocks` of the grid of `index` into `listed`, the time grids of its first tile's chunks as written read
    /// from their heads where the walk didn't read them.
    fn list_grid_blocks(&self, index: &GridIndex, blocks: impl Iterator<Item = GridBlock>, listed: &mut Listed) -> Result<(), StoreError> {
        let layout = index.shape.layout;
        let mut buf = Vec::new();
        let mut firsts = Vec::new();
        for b in blocks.filter(|b| b.entry.number == index.number) {
            let (at, list) = match b.entry.kind {
                BlockKind::Series => match (layout.overview(b.entry.level), listed.chunks.get_mut(usize::from(b.entry.level))) {
                    (Some(at), Some(list)) => (at, list),
                    _ => continue,
                },
                BlockKind::TileSummary => (layout, listed.summaries.entry(b.entry.level).or_default()),
                _ => continue,
            };
            let chunk = chunk_ref(b.piece, b.start, &b.entry);
            let tile = match (b.head, b.entry.tile.and_then(|n| at.unpack(n))) {
                (Some((tile, _)), _) | (None, Some(tile)) => tile,
                (None, None) => self.block_tile(&chunk, b.entry.kind, &mut buf)?,
            };
            push(list, &at, b.piece, b.start, &b.entry, tile);
            if b.entry.kind == BlockKind::Series && b.entry.level == 0 {
                firsts.push((b, tile));
            }
        }
        // the time grids of the first tile's chunks: those a fresh listing takes from their heads
        let first = index.chunks.first().and_then(|c| c.first_key_value()).map(|(k, _)| *k);
        let first = first.or_else(|| firsts.iter().filter_map(|(_, t)| layout.pack(t)).min());
        for (b, tile) in firsts.into_iter().filter(|(_, t)| first.is_some() && layout.pack(t) == first) {
            let grid = if let Some((_, grid)) = b.head {
                grid
            } else {
                let chunk = chunk_ref(b.piece, b.start, &b.entry);
                let block = self.tile_block(&TileRef { chunk, tile }, &mut buf)?;
                block.chunk().and_then(|c| c.head().grid)
            };
            let grid = grid.ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::NotSeriesChunk {
                first_item: b.entry.first_item,
            })))?;
            listed.rows.push((b.piece, StretchRow::of_entry(&b.entry, grid)));
        }
        Ok(())
    }

    /// The tile block `chunk` of kind `kind` states in its head.
    fn block_tile(&self, chunk: &ChunkRef, kind: BlockKind, buf: &mut Vec<u8>) -> Result<TileCoords, StoreError> {
        let block = self.tile_block(&TileRef { chunk: *chunk, tile: TileCoords::NONE }, buf)?;
        let damaged = || StoreError::Damaged(self.chunk_damage(chunk));
        match kind {
            BlockKind::Series => block.chunk().map(|c| c.head().tile).ok_or_else(damaged),
            _ => Summary::read(block.bytes())
                .map(|s| s.head().tile)
                .map_err(|e| StoreError::Codec(CodecError::SummaryBlock(e))),
        }
    }

    /// The cells of grid `index` in the box `cells` (as written, one range per fixed axis) at overview level `level`
    /// (0: as written) whose time steps meet the ticks `time`, a chunk at a time, by tile then time. A tile partly in
    /// the box gives all its cells; each chunk gives all its time steps. The open steps that meet `time` come after the
    /// chunks, a tile's at a time. A chunk that doesn't read is counted
    /// ([GridVisit::unread]) and passed over.
    pub fn grid_cells<T: GridValue + Default>(
        &self,
        index: &GridIndex,
        time: Range<i64>,
        cells: &[Range<u32>],
        level: u8,
        mut visit: impl FnMut(&GridCells<'_, T>),
    ) -> Result<GridVisit, StoreError> {
        let shape = &index.shape;
        let at = shape
            .layout
            .overview(level)
            .ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::Def("no such overview level"))))?;
        let tiles = shape
            .layout
            .tile_box(cells)
            .ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::Def("a box of other axes"))))?;
        let Some(blocks) = index.chunks.get(usize::from(level)) else {
            return Ok(GridVisit::default());
        };
        let mut out = GridVisit::default();
        let mut buf = Vec::new();
        let mut columns = [Vec::new(), Vec::new(), Vec::new()];
        for b in GridIndex::meeting(blocks, &tiles, &time) {
            let ranges = tile_ranges(&at, &b.tile);
            let read = self.judged((index.track, TileBlocks::Cells(level)), b, || {
                let block = self.tile_block(b, &mut buf)?;
                self.decode_tile(b, &block, (&at, level), shape, &mut columns)?;
                Ok(block.is_intact())
            });
            let intact = match read {
                Ok(intact) => intact,
                Err(e) => {
                    out.passed(e);
                    continue;
                }
            };
            out.blocks += 1;
            let [values, max, mean] = &columns;
            let values = if level == 0 {
                GridValues::Cells(values)
            } else {
                GridValues::Overview { min: values, max, mean }
            };
            visit(&GridCells {
                tile: b.tile,
                level,
                cells: &ranges,
                first_item: b.chunk.first_item,
                count: b.chunk.count,
                first_tick: b.chunk.first_tick,
                last_tick: b.chunk.last_tick,
                values,
                suspect: !intact,
            });
        }
        index.visit_open((&tiles, level, &time), &mut out, &mut visit);
        Ok(out)
    }

    /// The summary nodes of summary level `level` of the tiles of grid `index` in the box `cells` (as written) whose
    /// blocks meet the ticks `time`, by tile then time: every node of each block met, so the first and last may reach
    /// past `time`. A block that doesn't read is counted ([GridVisit::unread]) and passed over.
    pub fn grid_nodes(
        &self,
        index: &GridIndex,
        time: Range<i64>,
        cells: &[Range<u32>],
        level: u8,
        mut visit: impl FnMut(&GridNode<'_>),
    ) -> Result<GridVisit, StoreError> {
        let layout = &index.shape.layout;
        let tiles = layout
            .tile_box(cells)
            .ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::Def("a box of other axes"))))?;
        let Some(blocks) = index.summaries.get(&level) else {
            return Ok(GridVisit::default());
        };
        let mut out = GridVisit::default();
        let mut buf = Vec::new();
        for b in GridIndex::meeting(blocks, &tiles, &time) {
            let ranges = tile_ranges(layout, &b.tile);
            let read = self.judged((index.track, TileBlocks::Nodes(level)), b, || {
                let block = self.tile_block(b, &mut buf)?;
                let summary = Summary::read(block.bytes()).map_err(|e| StoreError::Codec(CodecError::SummaryBlock(e)))?;
                let head = summary.head();
                if head.tile != b.tile || head.level != level {
                    return Err(StoreError::Damaged(self.chunk_damage(&b.chunk)));
                }
                for k in 0..summary.node_count() {
                    let (Some((first_item, items)), Some(stats)) = (head.node_items(k as u64), summary.series_node(k)) else {
                        break;
                    };
                    visit(&GridNode { tile: b.tile, cells: &ranges, first_item, items, stats: &stats });
                }
                Ok(block.is_intact())
            });
            match read {
                Ok(_) => out.blocks += 1,
                Err(e) => out.passed(e),
            }
        }
        Ok(out)
    }

    /// What `read` gives of block `b`, one of `of` of grid track `track`: whether it read intact. What it found moves the
    /// block's verdict, and one whose verdict answers damage is not read again. A block whose bytes fail is read once
    /// more: a failure the second read does not repeat is no damage. `read` hands nothing out before it checked all.
    fn judged(
        &self,
        (track, of): (TrackId, TileBlocks),
        b: &TileRef,
        mut read: impl FnMut() -> Result<bool, StoreError>,
    ) -> Result<bool, StoreError> {
        let salvage = self.mode == ReadMode::Salvage;
        let cell = self.verdicts.tile_in(self.run, self.generation, track, (of, b.tile)).cell(b.chunk.first_item);
        if cell.get().answer(salvage) == Answer::Damage {
            return Err(StoreError::Damaged(self.chunk_damage(&b.chunk)));
        }
        let found = match read() {
            Err(e) if of_the_bytes(&e) => read(),
            found => found,
        };
        match &found {
            Ok(true) => cell.advance(Verdict::Intact),
            Ok(false) => cell.advance(Verdict::Salvaged),
            Err(e) if of_the_bytes(e) => cell.advance(if salvage { Verdict::Damaged } else { Verdict::Failed }),
            Err(_) => {}
        }
        found
    }

    /// The block of tile block `b`, read into `buf`: checked, or salvaged in [ReadMode::Salvage](super::ReadMode).
    fn tile_block<'b>(&self, b: &TileRef, buf: &'b mut Vec<u8>) -> Result<ww_tape::Block<'b>, StoreError> {
        match self.read_block(&b.chunk, buf)? {
            ChunkBlock::Read(block) => Ok(block),
            ChunkBlock::Skip => Err(StoreError::Damaged(self.chunk_damage(&b.chunk))),
            ChunkBlock::Stop(d) => Err(StoreError::Damaged(d)),
        }
    }

    /// Decode chunk `block` of tile block `b`, of overview level `level` laid out by `at`, into `columns`: the cells as
    /// written into the first, an overview's min, max and mean into the three. A chunk whose head names another tile
    /// or level than its index entry is damaged.
    fn decode_tile<T: Sample + Default + Clone>(
        &self,
        b: &TileRef,
        block: &ww_tape::Block<'_>,
        (at, level): (&TileLayout, u8),
        shape: &GridShape,
        columns: &mut [Vec<T>; 3],
    ) -> Result<(), StoreError> {
        let damaged = || StoreError::Damaged(self.chunk_damage(&b.chunk));
        let is_listed = |h: &ww_tape::ChunkHead| h.tile == b.tile && h.level == level && u64::from(h.count) == b.chunk.count;
        let chunk = block.chunk().filter(|c| is_listed(&c.head())).ok_or_else(damaged)?;
        let samples = |e| StoreError::Codec(CodecError::Samples(e));
        if level == 0 {
            // flags that no writer writes make a chunk damaged, whoever reads it first
            let flags = super::chunk::flag_runs(&chunk, block.is_intact());
            if matches!(flags, Some(Err(e)) if !matches!(e, ww_tape::FlagRunsError::Codec(_))) {
                return Err(damaged());
            }
            let n = at
                .tile_cells(&b.tile)
                .and_then(|c| usize::try_from(c.checked_mul(u64::from(chunk.head().count))?).ok())
                .ok_or_else(damaged)?;
            let col = chunk.find(ColumnKind::Samples, 0).ok_or_else(damaged)?;
            // before memory is taken for as many
            let read = Samples::of(&col, shape.shape, n).map_err(samples)?;
            let [values, ..] = columns;
            values.clear();
            values.resize(n * shape.lanes, T::default());
            return read.decode(0, values).map_err(samples);
        }
        let o = Overview::of(&chunk, &shape.layout, shape.shape).map_err(|e| StoreError::Codec(CodecError::Overview(e)))?;
        for (s, into) in [o.min(), o.max(), o.mean()].into_iter().zip(columns.iter_mut()) {
            into.clear();
            into.resize(o.cells() * shape.lanes, T::default());
            s.decode(0, into).map_err(samples)?;
        }
        Ok(())
    }
}

/// Whether `e` says a block's bytes are bad. A file that won't be read says nothing of them, nor do samples asked for as
/// another scalar than the track's.
fn of_the_bytes(e: &StoreError) -> bool {
    matches!(e, StoreError::Damaged(_) | StoreError::Codec(CodecError::SummaryBlock(_) | CodecError::Overview(_)))
}

impl GridIndex {
    /// A copy of the index, its lists shared.
    fn copy(&self) -> Self {
        Self {
            track: self.track,
            number: self.number,
            shape: self.shape.clone(),
            chunks: self.chunks.clone(),
            summaries: self.summaries.clone(),
            bytes: self.bytes,
            stretches: self.stretches.clone(),
            grids: self.grids.clone(),
            unlisted: Arc::clone(&self.unlisted),
            open: self.open.clone(),
            on: self.on.clone(),
        }
    }

    /// An empty listing of the grid's kinds and levels.
    fn listing(&self) -> Listed {
        Listed {
            chunks: vec![Listing::new(); self.chunks.len()],
            ..Listed::default()
        }
    }

    /// Let go of the blocks and time grids of the pieces before number `first`.
    fn unlist(&mut self, first: usize) {
        let drop_first = |blocks: &mut ByTile| -> u64 {
            let mut dropped = 0;
            for list in blocks.values_mut() {
                let n = list.partition_point(|b| b.chunk.piece < first);
                dropped += bytes_of(list.iter_from(0).take(n));
                list.drop_front(n);
            }
            blocks.retain(|_, list| list.len() > 0);
            dropped
        };
        let mut levels = self.chunks.iter_mut();
        self.bytes.cells -= levels.next().map_or(0, drop_first);
        self.bytes.summaries -= levels.chain(self.summaries.values_mut()).map(drop_first).sum::<u64>();
        self.summaries.retain(|_, blocks| !blocks.is_empty());
        if let Some(on) = &mut self.on {
            while let Some((_, n)) = on.rows.front().filter(|(p, _)| *p < first) {
                self.grids.drop_front(*n);
                on.rows.pop_front();
            }
        }
        self.stretches.drop_front(self.stretches.partition_point(|(_, p)| *p < first));
    }

    /// Take the blocks and time grids `listed` after those kept, and the time steps from the first tile's chunks as
    /// written. False when they don't follow those kept in item and piece order: listed whole, the index is kept as
    /// it is; listed on, it is out of order, to be listed again whole.
    fn take(&mut self, listed: Listed) -> bool {
        let mut on = self.on.take().unwrap_or_default();
        let first_tile = self.chunks.first().and_then(|c| c.first_key_value()).map(|(k, list)| (*k, list.len()));
        let mut levels = listed.chunks.iter().map(|l| bytes_of(l.values().flatten()));
        self.bytes.cells += levels.next().unwrap_or(0);
        self.bytes.summaries += levels.sum::<u64>() + bytes_of(listed.summaries.values().flat_map(BTreeMap::values).flatten());
        let mut ordered = true;
        let mut put = |blocks: &mut ByTile, listing: Listing| {
            for (tile, mut new) in listing {
                new.sort_by_key(block_order);
                let list = blocks.entry(tile).or_default();
                let mut before = list.last().copied();
                for b in new {
                    ordered &= before.is_none_or(|p| block_order(&p) <= block_order(&b) && p.chunk.piece <= b.chunk.piece);
                    list.push(b);
                    before = Some(b);
                }
            }
        };
        for (blocks, listing) in self.chunks.iter_mut().zip(listed.chunks) {
            put(blocks, listing);
        }
        for (level, listing) in listed.summaries {
            put(self.summaries.entry(level).or_default(), listing);
        }
        let mut rows = listed.rows;
        rows.sort_by_key(|(_, r)| r.first_item);
        let mut before = self.grids.last().map(|r| r.first_item).zip(on.rows.back().map(|(p, _)| *p));
        for (piece, r) in rows {
            ordered &= before.is_none_or(|(item, p)| item <= r.first_item && p <= piece);
            before = Some((r.first_item, piece));
            match on.rows.back_mut() {
                Some((p, n)) if *p == piece => *n += 1,
                _ => on.rows.push_back((piece, 1)),
            }
            self.grids.push(r);
        }
        self.take_stretches(first_tile);
        self.on = ordered.then_some(on);
        ordered
    }

    /// Take the time steps of the first tile's chunks as written past those kept, `first_tile` the first tile and its
    /// chunks before the last take: all of them again when the first tile is another.
    fn take_stretches(&mut self, first_tile: Option<(u128, usize)>) {
        let Some((tile, list)) = self.chunks.first().and_then(|c| c.first_key_value()) else {
            self.stretches = Segmented::default();
            return;
        };
        let from = match first_tile {
            Some((t, n)) if t == *tile => n,
            _ => {
                self.stretches = Segmented::default();
                0
            }
        };
        let grids = &self.grids;
        let grid_of = |item: u64| {
            let i = grids.partition_point(|r| r.first_item.get() <= item).checked_sub(1)?;
            grids.get(i).filter(|r| item < r.end_item.get()).map(|r| r.grid)
        };
        // a chunk whose piece states no grid for it is left out: its steps have no tick
        for b in list.iter_from(from) {
            if let Some(grid) = grid_of(b.chunk.first_item) {
                let s = GridStretch {
                    first_item: b.chunk.first_item,
                    count: b.chunk.count,
                    first_tick: b.chunk.first_tick,
                    last_tick: b.chunk.last_tick,
                    grid,
                };
                self.stretches.push((s, b.chunk.piece));
            }
        }
    }

    /// List the grid's blocks in piece `piece` of the source `t` reads, which the chain numbers `number` and which
    /// starts at byte `start` of its source, into `listed`: with `end`, those that start before that byte of the
    /// piece.
    fn list_piece<S: ww_tape::ByteSource>(
        &self,
        t: &TapeReader<S>,
        (number, piece, start): (usize, usize, u64),
        end: Option<u64>,
        listed: &mut Listed,
    ) -> Result<(), StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let id = ww_tape::TrackId::new(self.track.0);
        let entries = t.track_entries(piece, id).map_err(read_err)?;
        // another run's grid of the same identity (a rerun) shares the pieces, on axes of its own: its blocks have
        // another number, and only the blocks of this one are read by its layout
        let alone = entries.iter().filter(|e| e.kind == BlockKind::Series).all(|e| e.number == self.number);
        let own: Vec<IndexEntry> = entries
            .into_iter()
            .filter(|e| e.number == self.number && end.is_none_or(|end| e.offset < end))
            .collect();
        self.list_grids(t, (number, piece), (alone && end.is_none(), &own), &mut listed.rows)?;
        let layout = self.shape.layout;
        let mut buf = Vec::new();
        for e in &own {
            let (at, blocks) = match e.kind {
                BlockKind::Series => match (layout.overview(e.level), listed.chunks.get_mut(usize::from(e.level))) {
                    (Some(at), Some(blocks)) => (at, blocks),
                    _ => continue,
                },
                BlockKind::TileSummary => (layout, listed.summaries.entry(e.level).or_default()),
                _ => continue,
            };
            let tile = tile_in(t, piece, e, &at, &mut buf)?;
            push(blocks, &at, number, start, e, tile);
        }
        Ok(())
    }

    /// Take the time grids of the steps in piece `piece` of `t`, which the chain numbers `number`, into `rows`: from
    /// the stretch rows its final index states when they are of this grid's chunks `alone`, all of them, else from the
    /// heads of its chunks of one tile as written, of its blocks `own`.
    fn list_grids<S: ww_tape::ByteSource>(
        &self,
        t: &TapeReader<S>,
        (number, piece): (usize, usize),
        (alone, own): (bool, &[IndexEntry]),
        rows: &mut Vec<(usize, StretchRow)>,
    ) -> Result<(), StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        if alone {
            match t.series_stretches(piece, ww_tape::TrackId::new(self.track.0)) {
                Ok(Some(stated)) => {
                    rows.extend(stated.into_iter().map(|r| (number, r)));
                    return Ok(());
                }
                Ok(None) | Err(ww_tape::ReadError::Index(_)) => {}
                Err(e) => return Err(read_err(e)),
            }
        }
        let layout = &self.shape.layout;
        let mut buf = Vec::new();
        let mut chunks = Vec::new();
        for e in own.iter().filter(|e| e.kind == BlockKind::Series && e.level == 0) {
            if let Some(tile) = layout.pack(&tile_in(t, piece, e, layout, &mut buf)?) {
                chunks.push((tile, e));
            }
        }
        let first = chunks.iter().map(|(tile, _)| *tile).min();
        for (_, e) in chunks.iter().filter(|(tile, _)| Some(*tile) == first) {
            let head = t.read_chunk_head(piece, e, &mut buf).map_err(read_err)?;
            let grid = head.grid.ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::NotSeriesChunk {
                first_item: head.first_item,
            })))?;
            rows.push((number, StretchRow::of_entry(e, grid)));
        }
        Ok(())
    }
}

/// The tile of `layout` that block `entry` of piece `piece` is of: by its entry, else as the block's head says.
fn tile_in<S: ww_tape::ByteSource>(
    t: &TapeReader<S>,
    piece: usize,
    entry: &IndexEntry,
    layout: &TileLayout,
    buf: &mut Vec<u8>,
) -> Result<TileCoords, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    if let Some(tile) = entry.tile.and_then(|n| layout.unpack(n)) {
        return Ok(tile);
    }
    if entry.kind == BlockKind::Series {
        return Ok(t.read_chunk_head(piece, entry, buf).map_err(read_err)?.tile);
    }
    let block = t.read_block(piece, entry, buf).map_err(read_err)?;
    let summary = Summary::read(block.bytes()).map_err(|e| StoreError::Codec(CodecError::SummaryBlock(e)))?;
    Ok(summary.head().tile)
}

/// Put the block of `entry` of tile `tile` (of `layout`) in piece `number`, starting at byte `start`, into `blocks`.
fn push(blocks: &mut Listing, layout: &TileLayout, number: usize, start: u64, entry: &IndexEntry, tile: TileCoords) {
    if let Some(n) = layout.pack(&tile) {
        blocks.entry(n).or_default().push(TileRef { chunk: chunk_ref(number, start, entry), tile });
    }
}

/// The cells of tile `tile` of `layout` along each fixed axis.
fn tile_ranges(layout: &TileLayout, tile: &TileCoords) -> Vec<Range<u32>> {
    tile.as_slice()
        .iter()
        .enumerate()
        .map(|(axis, c)| layout.cell_range(axis, *c).unwrap_or(0..0))
        .collect()
}
