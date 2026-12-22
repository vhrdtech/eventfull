//! A grid's open time steps: those its writer in this process holds past the chunks placed, read beside them.
//!
//! The writer shares whole time steps as a series shares its open frames ([OpenSeries]), a time step's cells one
//! frame. The tiles' chunks of the same steps are placed one after the other, so each tile takes the open steps from
//! the end of its own chunks on: a step is read once. The levels of a space overview are made on the read.

use std::ops::Range;

use ww_tape::{ItemNum, Ratio64, TileBox, TileCoords, TileLayout};
use ww_tape_summary::OverviewCells;

use super::{GridCells, GridIndex, GridShape, GridStretch, GridValues, GridVisit, tile_ranges};
use crate::error::{CodecError, StoreError};
use crate::grid_writer::GridValue;
use crate::open_series::OpenSeries;

/// The open time steps a [GridIndex] takes in.
#[derive(Debug, Clone)]
pub(super) struct OpenSteps {
    frames: OpenSeries,
    /// Every step held, those the chunks hold too
    held: GridStretch,
    /// Those past the chunks of the first tile; None when they hold every one
    past: Option<GridStretch>,
}

impl OpenSteps {
    /// The steps of `frames`, `period` ticks each, the first tile's chunks ending before step `end`; None for no step,
    /// or steps whose ticks don't fit.
    pub fn new(frames: OpenSeries, period: Ratio64, end: u64) -> Option<Self> {
        let stretch = |items: Range<u64>| {
            let count = items.end.checked_sub(items.start).filter(|n| *n > 0)?;
            Some(GridStretch {
                first_item: items.start,
                count,
                first_tick: frames.grid().tick(period, ItemNum::new(items.start))?,
                last_tick: frames.grid().tick(period, ItemNum::new(items.end - 1))?,
                grid: frames.grid(),
            })
        };
        let items = frames.samples();
        let held = stretch(items.clone())?;
        let past = stretch(items.start.max(end)..items.end);
        Some(Self { frames, held, past })
    }

    /// Whether it was made of the same steps as `frames`.
    pub fn is_of(&self, frames: &OpenSeries) -> bool {
        self.frames.samples() == frames.samples() && self.frames.grid() == frames.grid()
    }

    /// The steps past the chunks of the first tile.
    pub fn past(&self) -> Option<&GridStretch> {
        self.past.as_ref()
    }

    /// The end of the steps a tile holds whose chunks end before step `end`.
    pub fn end_from(&self, end: u64) -> u64 {
        if self.held.first_item <= end {
            end.max(self.held.first_item + self.held.count)
        } else {
            end
        }
    }

    /// The steps past step `end`, a tile's chunks before it, that meet the ticks `time`; None for none.
    fn meeting(&self, period: Ratio64, end: u64, time: &Range<i64>) -> Option<Range<u64>> {
        let first = self.held.first_item.max(end);
        let from = match time.start.checked_sub(1).and_then(|t| self.held.item_at(period, t)) {
            Some(before) => first.max(before + 1),
            None => first,
        };
        let to = self.held.item_at(period, time.end.checked_sub(1)?)? + 1;
        (from < to).then_some(from..to)
    }
}

/// The tiles of box `tiles`, row-major.
fn tiles_of(tiles: &TileBox) -> Vec<TileCoords> {
    let mut all: Vec<Vec<u32>> = vec![Vec::new()];
    for (lo, hi) in tiles.ranges() {
        all = all.iter().flat_map(|c| (*lo..*hi).map(move |k| c.iter().copied().chain([k]).collect())).collect();
    }
    all.iter().filter_map(|c| TileCoords::new(c)).collect()
}

/// Where the cells `tile` of a time step's cells of `shape` lie in it, a run of values along the last axis at a time.
fn runs_of(shape: &GridShape, tile: &[Range<u32>]) -> Vec<Range<usize>> {
    let mut runs = vec![0..1usize];
    for (range, axis) in tile.iter().zip(&shape.axes) {
        let extent = axis.extent.0 as usize;
        let last = std::ptr::eq(axis, shape.axes.last().expect("the axis is one of them"));
        let (from, to) = (range.start as usize, range.end as usize);
        runs = runs
            .iter()
            .flat_map(|r| {
                let at = r.start * extent;
                let each = if last {
                    vec![at + from..at + to]
                } else {
                    (from..to).map(|k| at + k..at + k + 1).collect()
                };
                each.into_iter()
            })
            .collect();
    }
    runs.into_iter().map(|r| r.start * shape.lanes..r.end * shape.lanes).collect()
}

impl GridIndex {
    /// The end of tile `tile`'s chunks of overview level `level`, laid out by `at`; 0 for none.
    fn tile_end(&self, at: &TileLayout, level: u8, tile: &TileCoords) -> u64 {
        let list = at.pack(tile).and_then(|n| self.chunks.get(usize::from(level))?.get(&n));
        list.and_then(|l| l.last()).map_or(0, |b| b.chunk.end_item())
    }

    /// The tiles of the box `tiles` whose open steps past their chunks of level `level` meet the ticks `time`, each
    /// with those steps.
    fn open_meeting(&self, tiles: &TileBox, level: u8, time: &Range<i64>) -> Vec<(TileCoords, Range<u64>)> {
        let (Some(open), Some(at)) = (&self.open, self.shape.layout.overview(level)) else {
            return Vec::new();
        };
        if open.meeting(self.shape.period, 0, time).is_none() {
            return Vec::new();
        }
        let steps = |tile: &TileCoords| open.meeting(self.shape.period, self.tile_end(&at, level, tile), time);
        tiles_of(tiles).into_iter().filter_map(|t| Some((t, steps(&t)?))).collect()
    }

    /// The tiles [Self::visit_open] hands out for the same read.
    pub(super) fn open_blocks(&self, tiles: &TileBox, level: u8, time: &Range<i64>) -> usize {
        self.open_meeting(tiles, level, time).len()
    }

    /// Hand the open steps of the tiles in the box `tiles` that meet the ticks `time` to `visit`, a tile at a time, at
    /// overview level `level`, counted into `out`.
    pub(super) fn visit_open<T: GridValue>(
        &self,
        (tiles, level, time): (&TileBox, u8, &Range<i64>),
        out: &mut GridVisit,
        visit: &mut impl FnMut(&GridCells<'_, T>),
    ) {
        let Some(open) = &self.open else { return };
        for (tile, steps) in self.open_meeting(tiles, level, time) {
            match self.open_tile::<T>(open, (tile, level), steps, visit) {
                Ok(()) => out.blocks += 1,
                Err(e) => out.passed(e),
            }
        }
    }

    /// Hand the steps `steps` of `open` of one tile at an overview level to `visit`.
    fn open_tile<T: GridValue>(
        &self,
        open: &OpenSteps,
        (tile, level): (TileCoords, u8),
        steps: Range<u64>,
        visit: &mut impl FnMut(&GridCells<'_, T>),
    ) -> Result<(), StoreError> {
        let shape = &self.shape;
        let written = tile_ranges(&shape.layout, &tile);
        let values: Vec<T> = open.frames.read_parts(steps.clone(), &runs_of(shape, &written))?;
        let no_step = StoreError::Codec(CodecError::Series(ww_tape::SeriesError::Def("an open step without a tick")));
        let tick = |item| open.held.tick_of(shape.period, item);
        let (Some(first_tick), Some(last_tick)) = (tick(steps.start), tick(steps.end - 1)) else {
            return Err(no_step);
        };
        let at = shape.layout.overview(level);
        let cells = at.map_or_else(Vec::new, |at| tile_ranges(&at, &tile));
        let mut hand = |values: GridValues<'_, T>| {
            visit(&GridCells {
                tile,
                level,
                cells: &cells,
                first_item: steps.start,
                count: steps.end - steps.start,
                first_tick,
                last_tick,
                values,
                suspect: false,
            });
        };
        if level == 0 {
            hand(GridValues::Cells(&values));
            return Ok(());
        }
        let extents: Vec<u32> = written.iter().map(|r| r.end - r.start).collect();
        let count = usize::try_from(steps.end - steps.start).expect("open steps fit in memory");
        let failed = |e| StoreError::Codec(CodecError::OpenOverview(e));
        let mask = shape.layout.downsample();
        let mut overview = OverviewCells::of_cells(&values, count, &extents, shape.lanes, mask).map_err(failed)?;
        for _ in 1..level {
            overview = overview.halve(mask).map_err(failed)?;
        }
        hand(GridValues::Overview {
            min: overview.min(),
            max: overview.max(),
            mean: &overview.means(),
        });
        Ok(())
    }
}
