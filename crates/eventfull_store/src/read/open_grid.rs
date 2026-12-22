//! A grid's open time steps: those its writer in this process holds past the chunks placed, read by tile as the
//! chunks are ([GridIndex](super::grid::GridIndex)).
//!
//! The writer keeps whole time steps ([crate::open_series]); a read cuts the tiles asked for out of them, and halves
//! them for an overview level as the writer's mux does. They have no summary nodes: a view zoomed out in time reads
//! the steps past the last node from the cells.

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use ww_tape::samples::Scalar;
use ww_tape::{ItemNum, Ratio64, Sample, TileCoords, TileLayout};
use ww_tape_summary::OverviewCells;

use super::grid::{GridCells, GridIndex, GridShape, GridStretch, GridValues, tile_ranges};
use crate::error::{CodecError, StoreError};
use crate::open_series::OpenSeries;

/// A grid track's open time steps as a reader was given them, and the index that holds them, made on the first ask.
#[derive(Debug)]
pub(super) struct OpenGrid {
    pub steps: OpenSeries,
    pub index: OnceLock<Arc<GridIndex>>,
}

impl OpenGrid {
    pub fn new(steps: OpenSeries) -> Self {
        Self { steps, index: OnceLock::new() }
    }
}

/// The open time steps a grid index holds.
#[derive(Debug, Clone)]
pub(super) struct OpenSteps {
    /// From the first step some tile has no chunk of
    pub steps: OpenSeries,
    /// Those past the first tile's chunks; None when these hold them all
    pub stretch: Option<GridStretch>,
}

/// The steps `range` of `steps`, `period` ticks a step; None for none held, or ticks that don't fit.
fn stretch_of(steps: &OpenSeries, range: Range<u64>, period: Ratio64) -> Option<GridStretch> {
    let held = steps.samples();
    let first_item = held.start.max(range.start);
    let end = held.end.min(range.end);
    let count = end.checked_sub(first_item).filter(|n| *n > 0)?;
    let grid = steps.grid();
    Some(GridStretch {
        first_item,
        count,
        first_tick: grid.tick(period, ItemNum::new(first_item))?,
        last_tick: grid.tick(period, ItemNum::new(end - 1))?,
        grid,
    })
}

impl OpenSteps {
    /// The open time steps `steps` of a grid whose first tile's chunks end at step `end`; None when their ticks don't
    /// fit.
    pub fn past(steps: OpenSeries, end: u64, period: Ratio64) -> Option<Self> {
        stretch_of(&steps, 0..u64::MAX, period)?;
        let stretch = stretch_of(&steps, end..u64::MAX, period);
        Some(Self { steps, stretch })
    }

    /// The steps about the ticks `time`: from the last at or before its start to the last before its end.
    pub fn meeting(&self, period: Ratio64, time: &Range<i64>) -> Option<Range<u64>> {
        let all = stretch_of(&self.steps, 0..u64::MAX, period)?;
        if all.last_tick < time.start || time.is_empty() {
            return None;
        }
        let from = all.item_at(period, time.start).unwrap_or(all.first_item);
        let last = all.item_at(period, time.end.checked_sub(1)?)?;
        (from <= last).then_some(from..last.saturating_add(1))
    }

    /// The cells of each tile of `tiles`, with the open steps of it to read, of a grid of `shape` at overview level
    /// `level`, to `visit` as a chunk's are; the tiles handed out. The steps are read once for all of them.
    pub fn cells<T: Sample + Default + Clone>(
        &self,
        shape: &GridShape,
        tiles: &[(TileCoords, Range<u64>)],
        level: u8,
        visit: &mut impl FnMut(&GridCells<'_, T>),
    ) -> Result<usize, StoreError> {
        let (Some(at), Some(end)) = (shape.layout.overview(level), tiles.iter().map(|(_, s)| s.end).max()) else {
            return Ok(0);
        };
        let from = tiles.iter().map(|(_, s)| s.start).min().unwrap_or(end);
        let mut values = Vec::new();
        self.steps.read::<T>(from..end, &mut values)?;
        let step = shape.layout.extents().iter().map(|(e, _)| *e as usize).product::<usize>() * shape.lanes;
        let mut cells = Vec::new();
        let mut handed = 0;
        for (tile, steps) in tiles {
            let Some(part) = stretch_of(&self.steps, steps.clone(), shape.period) else {
                continue;
            };
            let written = tile_ranges(&shape.layout, tile);
            let skip = usize::try_from(part.first_item - from).expect("open steps fit memory");
            let count = usize::try_from(part.count).expect("open steps fit memory");
            cells.clear();
            for s in values.chunks_exact(step.max(1)).skip(skip).take(count) {
                cut_tile(s, (&shape.layout, &written, shape.lanes), &mut cells);
            }
            let halved = match level {
                0 => None,
                _ => Some(overview(&cells, (&extents_of(&written), shape.lanes), shape.layout.downsample(), level)?),
            };
            visit(&GridCells {
                tile: *tile,
                level,
                cells: &tile_ranges(&at, tile),
                first_item: part.first_item,
                count: part.count,
                first_tick: part.first_tick,
                last_tick: part.last_tick,
                values: match &halved {
                    None => GridValues::Cells(&cells),
                    Some([min, max, mean]) => GridValues::Overview { min, max, mean },
                },
                suspect: false,
            });
            handed += 1;
        }
        Ok(handed)
    }
}

/// The cells along each axis of the box `cells`.
fn extents_of(cells: &[Range<u32>]) -> Vec<u32> {
    cells.iter().map(|r| r.end - r.start).collect()
}

/// Appends the cells `tile` (a range along each fixed axis) of time step `step`, row-major over the axes of `layout`,
/// `lanes` scalars each, to `out`: a row of the last axis at a time.
fn cut_tile<T: Clone>(step: &[T], (layout, tile, lanes): (&TileLayout, &[Range<u32>], usize), out: &mut Vec<T>) {
    let Some((last, outer)) = tile.split_last() else { return };
    let mut rows = vec![0usize];
    for (r, (extent, _)) in outer.iter().zip(layout.extents()) {
        rows = rows.iter().flat_map(|at| r.clone().map(move |c| at * *extent as usize + c as usize)).collect();
    }
    let width = layout.extents().last().map_or(0, |(e, _)| *e as usize);
    for row in rows {
        let at = |c: u32| (row * width + c as usize) * lanes;
        out.extend_from_slice(step.get(at(last.start)..at(last.end)).unwrap_or_default());
    }
}

/// Every tile of `layout`, row-major, the last axis fastest.
pub(super) fn tiles_of(layout: &TileLayout) -> impl Iterator<Item = TileCoords> + use<> {
    let tiles = layout.tiles().to_vec();
    let count = tiles.iter().map(|t| u64::from(*t)).product::<u64>();
    (0..count).filter_map(move |mut n| {
        let mut at = vec![0u32; tiles.len()];
        for (c, t) in at.iter_mut().zip(&tiles).rev() {
            let t = u64::from(*t).max(1);
            *c = u32::try_from(n % t).ok()?;
            n /= t;
        }
        TileCoords::new(&at)
    })
}

/// The least, greatest and mean of a tile's `cells` as written, whole time steps of `extents` cells of `lanes` scalars,
/// at overview level `level` of the axes of `halve`: computed in the scalar the values are.
fn overview<T: Sample>(cells: &[T], of: (&[u32], usize), halve: u32, level: u8) -> Result<[Vec<T>; 3], StoreError> {
    match T::SCALAR {
        Scalar::I8 => halved::<i8, T>(cells, of, halve, level),
        Scalar::I16 => halved::<i16, T>(cells, of, halve, level),
        Scalar::I32 => halved::<i32, T>(cells, of, halve, level),
        Scalar::I64 => halved::<i64, T>(cells, of, halve, level),
        Scalar::U8 => halved::<u8, T>(cells, of, halve, level),
        Scalar::U16 => halved::<u16, T>(cells, of, halve, level),
        Scalar::U32 => halved::<u32, T>(cells, of, halve, level),
        Scalar::U64 => halved::<u64, T>(cells, of, halve, level),
        Scalar::F32 => halved::<f32, T>(cells, of, halve, level),
        Scalar::F64 => halved::<f64, T>(cells, of, halve, level),
        Scalar::Bool => halved::<bool, T>(cells, of, halve, level),
    }
}

/// [overview] in scalar `S`, the one `T` is.
fn halved<S: ww_tape_summary::Scalar + Sample, T: Sample>(
    cells: &[T],
    (extents, lanes): (&[u32], usize),
    halve: u32,
    level: u8,
) -> Result<[Vec<T>; 3], StoreError> {
    let refused = |_e| StoreError::Codec(CodecError::Series(ww_tape::SeriesError::Def("open time steps of other cells")));
    let written: Vec<S> = cells.iter().map(|v| S::from_bits(v.to_bits())).collect();
    let step = extents.iter().map(|e| *e as usize).product::<usize>() * lanes;
    let steps = written.len().checked_div(step).unwrap_or(0);
    let mut out = OverviewCells::of_cells(&written, steps, extents, lanes, halve).map_err(refused)?;
    for _ in 1..level {
        out = out.halve(halve).map_err(refused)?;
    }
    let back = |v: &[S]| v.iter().map(|v| T::from_bits(v.to_bits())).collect();
    Ok([back(out.min()), back(out.max()), back(&out.means())])
}
