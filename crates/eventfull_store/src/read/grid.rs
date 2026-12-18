//! Reads of grid tracks: series with fixed axes beside time (ww_tape's grids), read by tile.
//!
//! A grid's chunks each hold one tile, a box of cells of the fixed axes over a run of time steps, and its tiles share
//! item numbers: a grid stays out of the chain's lists of chunks and summary blocks, which a series reads by first
//! item ([Described::lists_chunks](crate::describe::Described::lists_chunks)). A reader lists a grid's chunks, its
//! space overview chunks and its tiles' summary blocks through ww_tape's index of each piece, once, into a
//! [GridIndex] kept until the next refresh. [ChainReader::grid_cells] reads the cells of a box over a range of ticks,
//! as written or at an overview level; [ChainReader::grid_nodes] reads each tile's summary nodes at a level, for a
//! view zoomed out in time. Both find their blocks by binary search per tile: the cost of a read follows the blocks
//! it returns, not the length of the track.

use std::collections::{BTreeMap, BTreeSet};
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

use super::series_summaries::node_shift;
use super::{ChainReader, ChunkBlock, ChunkRef, chunk_ref, read_err};
use crate::error::{CodecError, Refused, StoreError};
use crate::sources::PieceSources;
use crate::sync::Guarded;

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

/// A stretch of time steps one chunk of a grid's first tile holds, and where they lie in time.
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
type ByTile = BTreeMap<u128, Vec<TileRef>>;

/// A grid track's blocks as the index of each piece lists them, made once per reader and kept until a refresh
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
    /// The time steps by the chunks of the first tile as written, in order
    stretches: Vec<GridStretch>,
    /// The time grids of its steps as each piece states them, by first item
    grids: Vec<StretchRow>,
    /// Sources whose index didn't list the grid's blocks, with why: their blocks are not read
    unlisted: Vec<(usize, StoreError)>,
}

impl GridIndex {
    /// The grid's shape.
    pub fn shape(&self) -> &GridShape {
        &self.shape
    }

    /// The time steps the grid holds, in stretches of one chunk each, in item order.
    pub fn stretches(&self) -> &[GridStretch] {
        &self.stretches
    }

    /// The time steps the grid holds: from the first stretch's first item to the end of the last one's.
    pub fn items(&self) -> Range<u64> {
        let first = self.stretches.first().map_or(0, |s| s.first_item);
        let end = self.stretches.last().map_or(first, |s| s.first_item.saturating_add(s.count));
        first..end
    }

    /// The ticks the grid's time steps start at, from the first to the last; None for a grid without one.
    pub fn ticks(&self) -> Option<(i64, i64)> {
        Some((self.stretches.first()?.first_tick, self.stretches.last()?.last_tick))
    }

    /// The tick of time step `item`; None for one the grid doesn't hold.
    pub fn tick_of(&self, item: u64) -> Option<i64> {
        let i = self.stretches.partition_point(|s| s.first_item.saturating_add(s.count) <= item);
        self.stretches.get(i)?.tick_of(self.shape.period, item)
    }

    /// The time step that starts last at or before `tick`; None before the first.
    pub fn item_at(&self, tick: i64) -> Option<u64> {
        let i = self.stretches.partition_point(|s| s.first_tick <= tick).checked_sub(1)?;
        self.stretches.get(i)?.item_at(self.shape.period, tick)
    }

    /// The overview levels the grid has chunks of, 0 the cells as written, in order.
    pub fn levels(&self) -> impl Iterator<Item = u8> + '_ {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.is_empty())
            .filter_map(|(l, _)| u8::try_from(l).ok())
    }

    /// The summary levels the grid's tiles have blocks of, each with the log2 of the time steps a node of it holds.
    pub fn summary_levels(&self) -> impl Iterator<Item = (u8, u8)> + '_ {
        let base = self.shape.summaries.map(|s| s.base_shift);
        self.summaries.keys().filter_map(move |l| Some((*l, node_shift(base?, *l)?)))
    }

    /// The end of the time steps each tile holds in its blocks of kind and level `of`, from the grid's first step: a
    /// read of steps before it meets each tile's blocks of them (TL-231). The grid's first step while a tile has none.
    pub fn whole_end(&self, of: GridBlocks) -> u64 {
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
    /// `time`: those a read of them visits, counted from the index alone (TL-231).
    pub fn blocks_meeting(&self, of: GridBlocks, time: Range<i64>, cells: &[Range<u32>]) -> usize {
        let blocks = match of {
            GridBlocks::Cells(level) => self.chunks.get(usize::from(level)),
            GridBlocks::Nodes(level) => self.summaries.get(&level),
        };
        let (Some(blocks), Some(tiles)) = (blocks, self.shape.layout.tile_box(cells)) else {
            return 0;
        };
        Self::meeting(blocks, &tiles, &time).count()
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
            list.get(from..).unwrap_or_default().iter().take_while(move |b| b.chunk.first_tick < time.end)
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

/// One chunk of a grid's tile, as [ChainReader::grid_cells] hands it out.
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
    /// The blocks of grid track `track`, listed by the index of each piece once and kept until the next refresh.
    /// Refuses a track the chain doesn't hold and one that is not a grid ([Refused::WrongKind]).
    pub fn grid_index(&self, track: TrackId) -> Result<Arc<GridIndex>, StoreError> {
        if let Some(kept) = self.grids.held("no panic holds the grid indexes").get(&track) {
            return Ok(Arc::clone(kept));
        }
        let made = Arc::new(self.make_grid_index(track)?);
        self.grids.held("no panic holds the grid indexes").insert(track, Arc::clone(&made));
        Ok(made)
    }

    /// [Self::grid_index], made.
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
            stretches: Vec::new(),
            grids: Vec::new(),
            unlisted: Vec::new(),
            shape,
        };
        let mut by_source: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (number, at) in self.pieces.numbered() {
            by_source.entry(at.source).or_default().push((number, at.piece));
        }
        for (source, pieces) in by_source {
            let listed = self.sources.open(source).and_then(|src| {
                let t = TapeReader::open(&*src).map_err(read_err)?;
                for (number, piece) in &pieces {
                    let start = self.infos.get(source).and_then(|p| p.get(*piece)).expect("pieces name pieces of this reader").start;
                    index.list_piece(&t, (*number, *piece, start))?;
                }
                Ok(())
            });
            if let Err(e) = listed {
                index.unlisted.push((source, e));
            }
        }
        index.finish();
        Ok(index)
    }

    /// The cells of grid `index` in the box `cells` (as written, one range per fixed axis) at overview level `level`
    /// (0: as written) whose time steps meet the ticks `time`, a chunk at a time, by tile then time. A tile partly in
    /// the box gives all its cells; each chunk gives all its time steps. A chunk that doesn't read is counted
    /// ([GridVisit::unread]) and passed over.
    pub fn grid_cells<T: Sample + Default + Clone>(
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
            let block = match self.tile_block(b, &mut buf) {
                Ok(block) => block,
                Err(e) => {
                    out.passed(e);
                    continue;
                }
            };
            if let Err(e) = self.decode_tile(b, &block, (&at, level), shape, &mut columns) {
                out.passed(e);
                continue;
            }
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
                suspect: !block.is_intact(),
            });
        }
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
            let block = match self.tile_block(b, &mut buf) {
                Ok(block) => block,
                Err(e) => {
                    out.passed(e);
                    continue;
                }
            };
            let summary = match Summary::read(block.bytes()) {
                Ok(s) if s.head().tile == b.tile && s.head().level == level => s,
                Ok(_) => {
                    out.passed(StoreError::Damaged(self.chunk_damage(&b.chunk)));
                    continue;
                }
                Err(e) => {
                    out.passed(StoreError::Codec(CodecError::SummaryBlock(e)));
                    continue;
                }
            };
            out.blocks += 1;
            let head = summary.head();
            for k in 0..summary.node_count() {
                let (Some((first_item, items)), Some(stats)) = (head.node_items(k as u64), summary.series_node(k)) else {
                    break;
                };
                visit(&GridNode { tile: b.tile, cells: &ranges, first_item, items, stats: &stats });
            }
        }
        Ok(out)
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
        let chunk = block.chunk().filter(|c| c.head().tile == b.tile && c.head().level == level).ok_or_else(damaged)?;
        let samples = |e| StoreError::Codec(CodecError::Samples(e));
        if level == 0 {
            let n = at
                .tile_cells(&b.tile)
                .and_then(|c| usize::try_from(c.checked_mul(u64::from(chunk.head().count))?).ok())
                .ok_or_else(damaged)?;
            let col = chunk.find(ColumnKind::Samples, 0).ok_or_else(damaged)?;
            let [values, ..] = columns;
            values.clear();
            values.resize(n * shape.lanes, T::default());
            return Samples::of(&col, shape.shape, n).and_then(|s| s.decode(0, values)).map_err(samples);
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

impl GridIndex {
    /// List the grid's blocks in piece `piece` of the source `t` reads, which the chain numbers `number` and which
    /// starts at byte `start` of its source.
    fn list_piece<S: ww_tape::ByteSource>(
        &mut self,
        t: &TapeReader<S>,
        (number, piece, start): (usize, usize, u64),
    ) -> Result<(), StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let id = ww_tape::TrackId::new(self.track.0);
        let all = i64::MIN..i64::MAX;
        let entries = t.track_entries(piece, id).map_err(read_err)?;
        // another run's grid of the same identity (a rerun) shares the pieces: its blocks have another number
        let number_own = self.number;
        let own = move |e: &IndexEntry| e.number == number_own;
        let alone = entries.iter().filter(|e| e.kind == BlockKind::Series).all(own);
        self.list_grids(t, piece, alone)?;
        for (level, blocks) in self.chunks.iter_mut().enumerate() {
            let Some(at) = u8::try_from(level).ok().and_then(|l| self.shape.layout.overview(l)) else {
                continue;
            };
            let whole = whole_box(&at)?;
            for g in t
                .grid_tiles(piece, id, all.clone(), &whole)
                .map_err(read_err)?
                .into_iter()
                .filter(|g| g.entry.number == number_own)
            {
                push(blocks, &at, number, start, &g.entry, g.tile);
            }
        }
        let levels: BTreeSet<u8> = entries.iter().filter(|e| e.kind == BlockKind::TileSummary && own(e)).map(|e| e.level).collect();
        let layout = self.shape.layout;
        let whole = whole_box(&layout)?;
        for level in levels {
            let blocks = self.summaries.entry(level).or_default();
            for g in t
                .grid_summaries(piece, id, all.clone(), &whole, level)
                .map_err(read_err)?
                .into_iter()
                .filter(|g| g.entry.number == number_own)
            {
                push(blocks, &layout, number, start, &g.entry, g.tile);
            }
        }
        Ok(())
    }

    /// Take the time grids of the steps in piece `piece` of `t`: from the stretch rows its final index states when the
    /// piece holds the grid's chunks `alone`, of no other run's grid of its identity, else from the heads of its chunks
    /// of one tile as written.
    fn list_grids<S: ww_tape::ByteSource>(&mut self, t: &TapeReader<S>, piece: usize, alone: bool) -> Result<(), StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let id = ww_tape::TrackId::new(self.track.0);
        match t.series_stretches(piece, id) {
            Ok(Some(rows)) if alone => {
                self.grids.extend(rows);
                return Ok(());
            }
            Ok(_) | Err(ww_tape::ReadError::Index(_)) => {}
            Err(e) => return Err(read_err(e)),
        }
        let whole = whole_box(&self.shape.layout)?;
        let mut tiles = t.grid_tiles(piece, id, i64::MIN..i64::MAX, &whole).map_err(read_err)?;
        tiles.retain(|g| g.entry.number == self.number);
        let first = tiles.iter().filter_map(|g| self.shape.layout.pack(&g.tile)).min();
        let mut buf = Vec::new();
        for g in tiles.iter().filter(|g| first.is_some() && self.shape.layout.pack(&g.tile) == first) {
            let head = t.read_chunk_head(piece, &g.entry, &mut buf).map_err(read_err)?;
            let grid = head.grid.ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::NotSeriesChunk {
                first_item: head.first_item,
            })))?;
            self.grids.push(StretchRow::of_entry(&g.entry, grid));
        }
        Ok(())
    }

    /// Order each tile's blocks and take the time steps from the first tile's chunks as written.
    fn finish(&mut self) {
        for blocks in self.chunks.iter_mut().chain(self.summaries.values_mut()) {
            for list in blocks.values_mut() {
                list.sort_by_key(|b| (b.chunk.first_item, b.chunk.piece, b.chunk.offset));
            }
        }
        self.grids.sort_by_key(|r| r.first_item);
        let grids = &self.grids;
        let grid_of = |item: u64| {
            let i = grids.partition_point(|r| r.first_item.get() <= item).checked_sub(1)?;
            grids.get(i).filter(|r| item < r.end_item.get()).map(|r| r.grid)
        };
        let first = self.chunks.first().and_then(|c| c.first_key_value()).map(|(_, l)| l);
        // a chunk whose piece states no grid for it is left out: its steps have no tick
        self.stretches = first
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some(GridStretch {
                    first_item: b.chunk.first_item,
                    count: b.chunk.count,
                    first_tick: b.chunk.first_tick,
                    last_tick: b.chunk.last_tick,
                    grid: grid_of(b.chunk.first_item)?,
                })
            })
            .collect();
    }
}

/// Put the block of `entry` of tile `tile` (of `layout`) in piece `number`, starting at byte `start`, into `blocks`.
fn push(blocks: &mut ByTile, layout: &TileLayout, number: usize, start: u64, entry: &IndexEntry, tile: TileCoords) {
    if let Some(n) = layout.pack(&tile) {
        blocks.entry(n).or_default().push(TileRef { chunk: chunk_ref(number, start, entry), tile });
    }
}

/// The box of every cell of `layout`.
fn whole_box(layout: &TileLayout) -> Result<TileBox, StoreError> {
    let cells: Vec<Range<u32>> = layout.extents().iter().map(|(e, _)| 0..*e).collect();
    layout
        .tile_box(&cells)
        .ok_or(StoreError::Codec(CodecError::Series(ww_tape::SeriesError::Def("a layout without its own box"))))
}

/// The cells of tile `tile` of `layout` along each fixed axis.
fn tile_ranges(layout: &TileLayout, tile: &TileCoords) -> Vec<Range<u32>> {
    tile.as_slice()
        .iter()
        .enumerate()
        .map(|(axis, c)| layout.cell_range(axis, *c).unwrap_or(0..0))
        .collect()
}
