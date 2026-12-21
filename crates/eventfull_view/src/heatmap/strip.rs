//! A heat-map lane's levels by time step, kept between layouts (TL-231): a pan or a zoom draws what earlier layouts
//! read and reads only what its window adds, at most a budget of blocks a layout.
//!
//! A strip holds the levels of one kind and level of the grid's blocks at the lane's rows, a column per time step of
//! chunks or per summary node, in units of [UNIT_COLUMNS] columns read a band of tiles at a time. A layout whose
//! budget ends before its window's units are read shows a coarser strip where they are not, and says it is pending.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, GridBlocks, GridIndex, GridValues, GridVisit, PieceSources, StoreError};
use ww_tape::{Element, ElementDesc, Sample};

use super::{HeatmapError, LevelScale, lane_level};

/// Columns of a strip a unit holds: a strip is read and kept a unit at a time.
const UNIT_COLUMNS: u64 = 256;
/// Bands of tiles across a unit is read in, from the fixed axis' low end: a layout's budget may end within a unit.
const BANDS: usize = 8;
/// Bytes of levels a lane keeps at most, past those of the units its last layout drew.
const STRIP_BYTES_MAX: usize = 64 << 20;

/// What a strip holds: levels of which blocks, how many time steps a column, at how many rows, on which scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct StripKey {
    /// The blocks read.
    pub blocks: GridBlocks,
    /// The log2 of the time steps a column spans: 0 for chunks, a node's for summaries.
    pub shift: u8,
    /// The lane's rows.
    pub rows: usize,
    /// How values become levels.
    pub scale: LevelScale,
}

impl StripKey {
    /// The columns of the strip time steps `items` lie in.
    pub(super) fn columns(&self, items: &Range<u64>) -> Range<u64> {
        let ceil = (1u64 << self.shift) - 1;
        (items.start >> self.shift)..(items.end.saturating_add(ceil) >> self.shift)
    }
}

/// What a read takes from the grid besides the blocks: its fixed axis' cells, its values' scale, the ticks half a
/// step spans.
pub(super) struct Reading<'a> {
    pub index: &'a GridIndex,
    /// Cells of the fixed axis as written.
    pub extent: u32,
    /// The grid's values' scale.
    pub value_scale: f64,
    /// Ticks half a time step spans, each side of its tick.
    pub half: i64,
}

impl Reading<'_> {
    /// The rows cells `cells` of a level `per` cells as written wide cover, of `rows`.
    fn rows_of(&self, cells: &Range<u32>, per: f64, rows: usize) -> Range<usize> {
        let k = per * rows as f64 / f64::from(self.extent.max(1));
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "rows of the raster")]
        let r = ((f64::from(cells.start) * k).floor() as usize)..((f64::from(cells.end) * k).ceil() as usize).min(rows);
        r
    }

    /// The tiles across.
    fn tile(&self) -> u32 {
        self.index.shape().layout.extents().first().map_or(self.extent, |(_, t)| *t).max(1)
    }

    /// The ticks of the time steps of units `run` of strip `key` the grid holds from step `from`; None for none.
    fn ticks(&self, key: &StripKey, (run, from): (&Range<u64>, u64)) -> Option<Range<i64>> {
        let held = self.index.items();
        let items =
            ((run.start * UNIT_COLUMNS) << key.shift).max(held.start).max(from)..((run.end * UNIT_COLUMNS) << key.shift).min(held.end);
        let lo = self.index.tick_of(items.start).filter(|_| !items.is_empty())?;
        let hi = self.index.tick_of(items.end.checked_sub(1)?)?;
        Some(lo..hi.saturating_add(1))
    }

    /// The blocks a read of bands `bands` of units `run` of strip `key` from step `from` visits.
    fn blocks(&self, key: &StripKey, (run, from): (&Range<u64>, u64), bands: Range<usize>) -> usize {
        let cells = self.band(bands);
        self.ticks(key, (run, from))
            .filter(|_| !cells.is_empty())
            .map_or(0, |t| self.index.blocks_meeting(key.blocks, t, std::slice::from_ref(&cells)))
    }

    /// The cells as written of bands `bands` of tiles across.
    fn band(&self, bands: Range<usize>) -> Range<u32> {
        let tile = self.tile();
        let tiles = self.extent.div_ceil(tile);
        #[expect(clippy::cast_possible_truncation, reason = "a band of tiles, below the tiles' count")]
        let at = |b: usize| (u64::from(tiles) * b as u64 / BANDS as u64) as u32;
        (at(bands.start) * tile).min(self.extent)..(at(bands.end) * tile).min(self.extent)
    }
}

/// [UNIT_COLUMNS] columns of a strip.
#[derive(Debug, Clone)]
struct Unit {
    /// Levels, a column's rows after another's: NaN where none.
    levels: Vec<f32>,
    /// The ticks each column spans, lowest and highest; the lowest above the highest for a column without steps.
    ticks: Vec<(i64, i64)>,
    /// Bands read.
    bands: usize,
    /// Blocks that met it and didn't read.
    unread: usize,
    /// Its time steps reached past those every tile held when it was read: read again from a new index.
    partial: bool,
    /// The time steps before which it holds every band: a new index reads it again from there, the levels before kept.
    whole: u64,
    /// The time steps every tile held when it was read, from the first of a column: [Self::whole] once all its bands
    /// are read.
    reached: u64,
    /// The grid's time steps when it was read: a new index of as many, and as many whole, adds nothing to it.
    held: u64,
    /// The layout that drew it last.
    used: u64,
}

impl Unit {
    fn new(rows: usize) -> Self {
        let columns = usize::try_from(UNIT_COLUMNS).expect("a unit's columns fit memory");
        Self {
            levels: vec![f32::NAN; columns * rows],
            ticks: vec![(i64::MAX, i64::MIN); columns],
            bands: 0,
            unread: 0,
            partial: false,
            whole: 0,
            reached: 0,
            held: 0,
            used: 0,
        }
    }

    fn bytes(&self) -> usize {
        self.levels.len() * size_of::<f32>() + self.ticks.len() * size_of::<(i64, i64)>()
    }

    /// The rows of `rows` its bands read hold, from row 0, at column `column` of strip `key`: all of them before
    /// [Self::whole].
    fn read_rows(&self, reading: &Reading<'_>, (key, column): (&StripKey, u64), rows: usize) -> usize {
        if self.bands >= BANDS || (column + 1) << key.shift <= self.whole {
            return rows;
        }
        reading.rows_of(&reading.band(self.bands..self.bands + 1), 1.0, rows).start
    }

    /// Ready to be read again from a new index past the steps it holds whole, its levels kept: a growing grid's unit
    /// read again from the bottom at each batch drew a staircase of empty tiles.
    fn stale(&mut self) {
        if self.bands >= BANDS {
            self.whole = self.whole.max(self.reached);
        }
        self.bands = 0;
        self.partial = false;
    }
}

#[derive(Debug, Clone)]
struct Strip {
    key: StripKey,
    units: BTreeMap<u64, Unit>,
}

/// The strips of a lane's grid.
#[derive(Debug, Clone, Default)]
pub(super) struct Strips {
    /// The grid's track and run: another run's grid of the same track, a rerun or another file's, holds other cells
    /// under the same steps.
    grid: Option<(TrackId, Option<RunId>)>,
    /// The grid's time steps when last renewed.
    items: Range<u64>,
    /// The grid's time steps before it last grew: a unit read from there on holds only steps added since, read across
    /// all bands at once.
    grown_from: Option<u64>,
    strips: Vec<Strip>,
    bytes: usize,
    /// Layouts so far: the last names the units it drew.
    layouts: u64,
}

/// Where a layout draws: the raster and its columns, and the columns' spans from a step's ticks.
pub(super) struct Canvas<'a, F: Fn(i64, i64) -> Range<usize>> {
    /// The levels, a column's rows after another's.
    pub levels: &'a mut [f32],
    pub span: F,
    /// The rows of each column the main strip covers, from row 0: a preview draws only above them.
    pub covered: &'a mut [usize],
}

impl Strips {
    /// Ready for a layout of `grid`, a track of a run, from `index`, `fresh` when it is another than the last layout's:
    /// a unit a new index holds more of is read again past the steps it holds whole; all is let go for another grid
    /// or when the grid's steps no longer begin where they did or got fewer.
    pub(super) fn renew(&mut self, grid: (TrackId, Option<RunId>), index: &GridIndex, fresh: bool) {
        let items = index.items();
        if self.grid != Some(grid) || items.start != self.items.start || items.end < self.items.end {
            self.strips.clear();
            self.grid = Some(grid);
            self.grown_from = None;
        } else if fresh {
            if items.end > self.items.end {
                self.grown_from = Some(self.items.end);
            }
            for s in &mut self.strips {
                // a reader refreshed by another run's writes gives a new index of the same steps: read on
                let reached = (index.whole_end(s.key.blocks) >> s.key.shift) << s.key.shift;
                for u in s.units.values_mut().filter(|u| u.partial && (u.reached, u.held) != (reached, items.end)) {
                    u.stale();
                }
            }
        }
        self.bytes = self.strips.iter().flat_map(|s| s.units.values()).map(Unit::bytes).sum();
        self.items = items;
        self.layouts += 1;
    }

    /// Whether every unit of `columns` of strip `key` is read whole.
    pub(super) fn whole(&self, key: &StripKey, columns: &Range<u64>) -> bool {
        let Some(s) = self.strips.iter().find(|s| s.key == *key) else {
            return columns.is_empty();
        };
        units(columns).all(|u| s.units.get(&u).is_some_and(|u| u.bands >= BANDS))
    }

    /// Read the units of `columns` of strip `key` not read yet while `budget` lasts, a band of tiles at a time: each
    /// band across the units before the next, from the middle out, a run of neighbouring units in one read whose
    /// blocks the budget holds, one unit past it; the blocks read. A unit read again past the steps it holds whole, or
    /// one of steps the grid added when it last grew, is read across all bands at once, past the budget: a growing
    /// grid's new steps show as whole columns, not low rows first.
    pub(super) fn read<P: PieceSources>(
        &mut self,
        chain: &ChainReader<P>,
        reading: &Reading<'_>,
        key: StripKey,
        columns: &Range<u64>,
        budget: &mut usize,
    ) -> Result<usize, HeatmapError> {
        let at = self.strips.iter().position(|s| s.key == key).unwrap_or_else(|| {
            self.strips.push(Strip { key, units: BTreeMap::new() });
            self.strips.len() - 1
        });
        let grown_from = self.grown_from;
        let Some(strip) = self.strips.get_mut(at) else { return Ok(0) };
        let wanted = units(columns);
        for u in wanted.clone() {
            strip.units.entry(u).or_insert_with(|| {
                let unit = Unit::new(key.rows);
                self.bytes += unit.bytes();
                unit
            });
        }
        let mut order: Vec<u64> = wanted.clone().collect();
        let middle = u64::midpoint(columns.start, columns.end) / UNIT_COLUMNS;
        order.sort_by_key(|u| u.abs_diff(middle));
        let mut read = 0;
        for band in 0..BANDS {
            for u in &order {
                // the bands a unit at this band reads: all at once past the steps it holds whole, or from those the
                // grid added when it last grew
                let bands_of = |v: &u64| {
                    let unit = strip.units.get(v).filter(|unit| unit.bands == band)?;
                    let first = (v * UNIT_COLUMNS) << key.shift;
                    let new = unit.whole > first || grown_from.is_some_and(|g| first >= g);
                    Some(if band == 0 && new { 0..BANDS } else { band..band + 1 })
                };
                let Some(bands) = bands_of(u).filter(|b| *budget > 0 || b.len() == BANDS) else {
                    continue;
                };
                // the run grows a unit a side at a time while the budget holds its blocks, or its steps are new
                let mut run = *u..*u + 1;
                loop {
                    let mut grown = false;
                    for next in [run.start.checked_sub(1).map(|s| s..run.end), Some(run.start..run.end + 1)].into_iter().flatten() {
                        let edge = if next.start < run.start { next.start } else { next.end - 1 };
                        let from = strip.units.get(&next.start).map_or(0, |u| u.whole);
                        if wanted.contains(&edge)
                            && bands_of(&edge).as_ref() == Some(&bands)
                            && (bands.len() == BANDS || reading.blocks(&key, (&next, from), bands.clone()) <= *budget)
                        {
                            run = next;
                            grown = true;
                        }
                    }
                    if !grown {
                        break;
                    }
                }
                let blocks = read_band(chain, reading, &key, (&run, bands.clone()), &mut strip.units)?;
                read += blocks;
                // a band of no blocks costs one: a window past the grid's end still ends
                *budget = budget.saturating_sub(blocks.max(1));
            }
        }
        Ok(read)
    }

    /// Draw the units of `columns` of strip `key` onto `canvas`, keeping the highest level of each point; a preview
    /// only above the rows the main strip covers, the main strip marking them. The blocks that met them and didn't read.
    pub(super) fn draw<F: Fn(i64, i64) -> Range<usize>>(
        &mut self,
        (reading, key, columns): (&Reading<'_>, &StripKey, &Range<u64>),
        canvas: &mut Canvas<'_, F>,
        preview: bool,
    ) -> usize {
        let layouts = self.layouts;
        let Some(strip) = self.strips.iter_mut().find(|s| s.key == *key) else {
            return 0;
        };
        let rows = key.rows;
        let mut unread = 0;
        for u in units(columns) {
            let Some(unit) = strip.units.get_mut(&u) else { continue };
            unit.used = layouts;
            unread += unit.unread;
            let first = u * UNIT_COLUMNS;
            let from = usize::try_from(columns.start.saturating_sub(first)).unwrap_or(usize::MAX);
            let to = usize::try_from(columns.end.saturating_sub(first)).unwrap_or(usize::MAX);
            for (c, (lo, hi)) in unit.ticks.iter().enumerate().take(to).skip(from) {
                if lo > hi {
                    continue;
                }
                let xs = (canvas.span)(*lo, *hi);
                let covers = unit.read_rows(reading, (key, first + c as u64), rows);
                let Some(levels) = unit.levels.get(c * rows..(c + 1) * rows) else {
                    continue;
                };
                if !preview {
                    for x in xs.clone() {
                        if let Some(k) = canvas.covered.get_mut(x) {
                            *k = (*k).max(covers);
                        }
                    }
                }
                for x in xs {
                    let from = if preview {
                        canvas.covered.get(x).copied().unwrap_or(rows)
                    } else {
                        0
                    };
                    let Some(to) = canvas.levels.get_mut(x * rows..(x + 1) * rows) else {
                        continue;
                    };
                    // the higher, a NaN (no level) giving way to a number
                    for (at, level) in to.iter_mut().zip(levels).skip(from) {
                        *at = at.max(*level);
                    }
                }
            }
        }
        unread
    }

    /// Let go of the units the last layout didn't draw, least lately drawn first, while the strips keep more than
    /// [STRIP_BYTES_MAX].
    pub(super) fn trim(&mut self) {
        if self.bytes <= STRIP_BYTES_MAX {
            return;
        }
        let mut old: Vec<(u64, usize, u64)> = self
            .strips
            .iter()
            .enumerate()
            .flat_map(|(s, strip)| strip.units.iter().map(move |(u, unit)| (unit.used, s, *u)))
            .filter(|(used, ..)| *used < self.layouts)
            .collect();
        old.sort_unstable();
        for (_, s, u) in old {
            if self.bytes <= STRIP_BYTES_MAX {
                break;
            }
            if let Some(unit) = self.strips.get_mut(s).and_then(|strip| strip.units.remove(&u)) {
                self.bytes = self.bytes.saturating_sub(unit.bytes());
            }
        }
        self.strips.retain(|s| !s.units.is_empty());
    }
}

/// The units columns `columns` lie in.
fn units(columns: &Range<u64>) -> Range<u64> {
    if columns.is_empty() {
        return 0..0;
    }
    (columns.start / UNIT_COLUMNS)..columns.end.div_ceil(UNIT_COLUMNS)
}

/// Read bands `bands` of the units `run` of strip `key`, each at their first; the blocks read.
fn read_band<P: PieceSources>(
    chain: &ChainReader<P>,
    reading: &Reading<'_>,
    key: &StripKey,
    (run, bands): (&Range<u64>, Range<usize>),
    units: &mut BTreeMap<u64, Unit>,
) -> Result<usize, HeatmapError> {
    let index = reading.index;
    let whole_end = index.whole_end(key.blocks);
    let shift = key.shift;
    let mut open: Vec<&mut Unit> = units.range_mut(run.clone()).map(|(_, u)| u).collect();
    // the steps the run's later units hold whole are none past their first: they lie past the first's
    let from = open.first().map_or(0, |u| u.whole);
    for (v, unit) in run.clone().zip(open.iter_mut()) {
        unit.bands = bands.end;
        unit.partial |= ((v + 1) * UNIT_COLUMNS) << shift > whole_end;
        unit.reached = (whole_end >> shift) << shift;
        unit.held = index.items().end;
    }
    let cells = reading.band(bands);
    let Some(ticks) = reading.ticks(key, (run, from)).filter(|_| !cells.is_empty()) else {
        return Ok(0);
    };
    let rows = key.rows;
    let half = reading.half;
    let level_of = |v: f64| lane_level(key.scale, v * reading.value_scale);
    // the unit of the run and the column of time step `item`
    let place = |item: u64| {
        let column = item >> shift;
        let v = (column / UNIT_COLUMNS).checked_sub(run.start)?;
        Some((usize::try_from(v).ok()?, usize::try_from(column % UNIT_COLUMNS).ok()?))
    };
    let box_ = std::slice::from_ref(&cells);
    let visit = match key.blocks {
        GridBlocks::Cells(level) => {
            let per = 1u32 << level.min(31);
            let of_level = reading.extent.div_ceil(per);
            let row_of: Vec<Range<usize>> = (0..of_level).map(|c| reading.rows_of(&(c..c + 1), f64::from(per), rows)).collect();
            let mut on_block = |(first_item, count): (u64, u64), cells: Range<u32>, values: &[f64]| {
                let width = cells.len();
                for k in 0..count {
                    let item = first_item + k;
                    let Some((v, column)) = place(item) else { continue };
                    let Some(unit) = open.get_mut(v) else { continue };
                    if let Some(t) = unit.ticks.get_mut(column)
                        && t.0 > t.1
                        && let Some(tick) = index.tick_of(item)
                    {
                        *t = (tick.saturating_sub(half), tick.saturating_add(half));
                    }
                    let at = usize::try_from(k).unwrap_or(usize::MAX).saturating_mul(width);
                    let Some(levels) = unit.levels.get_mut(column * rows..(column + 1) * rows) else {
                        continue;
                    };
                    for (j, cell) in cells.clone().enumerate() {
                        let (Some(v), Some(r)) = (values.get(at + j), row_of.get(cell as usize)) else {
                            continue;
                        };
                        put(levels, r.clone(), level_of(*v));
                    }
                }
            };
            read_cells(chain, index, (ticks, box_, level), &mut on_block)?
        }
        GridBlocks::Nodes(level) => chain.grid_nodes(index, ticks, box_, level, |n| {
            let Some((v, column)) = place(n.first_item) else { return };
            let Some(unit) = open.get_mut(v) else { return };
            let last = n.first_item + n.items.saturating_sub(1);
            if let (Some(a), Some(b), Some(t)) = (index.tick_of(n.first_item), index.tick_of(last), unit.ticks.get_mut(column)) {
                *t = (t.0.min(a.saturating_sub(half)), t.1.max(b.saturating_add(half)));
            }
            let Some(c) = n.stats.channels.first() else { return };
            let r = reading.rows_of(&n.cells.first().cloned().unwrap_or(0..0), 1.0, rows);
            if let Some(levels) = unit.levels.get_mut(column * rows..(column + 1) * rows) {
                put(levels, r, level_of(c.max[0].as_f64()));
            }
        })?,
    };
    // the run's blocks that didn't read, counted once: by its first unit
    if let Some(unit) = open.first_mut() {
        unit.unread += visit.unread;
    }
    Ok(visit.blocks + visit.unread)
}

/// Read the cells of `level` of grid `index` in `box_` over the ticks `ticks`, the greatest an overview cell covers:
/// `on_block` takes each block's first time step and count, its cells across and its values. Refused for a grid of
/// other values than f32, i16 and u32.
pub(super) fn read_cells<P: PieceSources>(
    chain: &ChainReader<P>,
    index: &GridIndex,
    at: (Range<i64>, &[Range<u32>], u8),
    on_block: &mut impl FnMut((u64, u64), Range<u32>, &[f64]),
) -> Result<GridVisit, HeatmapError> {
    let element = index.shape().shape.element;
    Ok(if element == ElementDesc::of(Element::F32) {
        read_cells_of::<f32, P>(chain, index, at, on_block)?
    } else if element == ElementDesc::of(Element::I16) {
        read_cells_of::<i16, P>(chain, index, at, on_block)?
    } else if element == ElementDesc::of(Element::U32) {
        read_cells_of::<u32, P>(chain, index, at, on_block)?
    } else {
        return Err(HeatmapError::Shape);
    })
}

/// [read_cells] of values of type `T`.
fn read_cells_of<T: Sample + Default + Clone, P: PieceSources>(
    chain: &ChainReader<P>,
    index: &GridIndex,
    (ticks, box_, level): (Range<i64>, &[Range<u32>], u8),
    on_block: &mut impl FnMut((u64, u64), Range<u32>, &[f64]),
) -> Result<GridVisit, StoreError>
where
    f64: From<T>,
{
    let mut values = Vec::new();
    chain.grid_cells::<T>(index, ticks, box_, level, |c| {
        let v = match c.values {
            GridValues::Cells(v) => v,
            GridValues::Overview { max, .. } => max,
        };
        values.clear();
        values.extend(v.iter().map(|x| f64::from(*x)));
        on_block((c.first_item, c.count), c.cells.first().cloned().unwrap_or(0..0), &values);
    })
}

/// Put `level` at `rows` of a column's `levels`, keeping the highest.
fn put(levels: &mut [f32], rows: Range<usize>, level: f32) {
    if level.is_nan() {
        return;
    }
    for r in rows {
        if let Some(at) = levels.get_mut(r)
            && (at.is_nan() || *at < level)
        {
            *at = level;
        }
    }
}
