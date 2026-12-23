//! A track's chunks along time: a strip of boxes for each run it is made of, and a grid's chunks over its axis.

use eventfull_core::RunId;
use eventfull_store::{ChunksExplain, GridIndex, LayerPlace, ResidencyColumn};

use super::file::FilePicture;
use crate::heatmap;

/// Columns of a [`TileMap`].
pub const TILE_MAP_COLUMNS: usize = 256;
/// The most rows of a [`TileMap`]: an axis of more tiles joins them.
pub const TILE_MAP_ROWS_MAX: usize = 64;

/// The way from a run's clock to the lane's.
#[derive(Debug, Clone, Default)]
pub(super) struct Placed(pub(super) Option<LayerPlace>);

impl Placed {
    pub(super) fn tick(&self, t: i64) -> i64 {
        self.0.as_ref().map_or(t, |p| p.bound(t))
    }

    pub(super) fn ticks(&self, (a, b): (i64, i64)) -> (i64, i64) {
        let a = self.tick(a);
        (a, self.tick(b).max(a))
    }
}

/// Chunks beside each other along time, drawn as one box: one chunk unless there are more than a figure has room for.
#[derive(Debug, Clone, PartialEq)]
pub struct TimeBox {
    /// The numbers of its items, from the first to past the last.
    pub items: (u64, u64),
    /// From its first item's start to the end of the last, on the lane's clock.
    pub ticks: (i64, i64),
    /// Its blocks: a grid has one a tile.
    pub blocks: usize,
    /// Their bytes.
    pub bytes: u64,
    /// Where its chunks are, and whether they read.
    pub states: ResidencyColumn,
    /// The place in [`FilePicture::chunks`] of the chunks it shows; none in another run's strip.
    pub chunk: Option<usize>,
}

/// The items of a run being written that are in no chunk yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenItems {
    /// How many.
    pub items: u64,
    /// From the first one's start to the last one's, on the lane's clock.
    pub ticks: (i64, i64),
}

/// The chunks of one run of the track along time.
#[derive(Debug, Clone, PartialEq)]
pub struct TimeStrip {
    /// The run.
    pub run: RunId,
    /// Its chunks in order.
    pub boxes: Vec<TimeBox>,
    /// The items in no chunk yet.
    pub open: Option<OpenItems>,
    /// Stretches whose items a memory bound dropped, on the lane's clock.
    pub dropped: Vec<(i64, i64)>,
    /// Whether the run's payloads were pruned: its stream file keeps the times alone.
    pub pruned: bool,
    /// Why the run did not read; it has no boxes then.
    pub failed: Option<String>,
}

impl TimeStrip {
    /// A strip that says why its run did not read.
    pub(super) fn failed(run: RunId, why: String) -> Self {
        Self {
            run,
            boxes: Vec::new(),
            open: None,
            dropped: Vec::new(),
            pruned: false,
            failed: Some(why),
        }
    }

    /// The strip of `run` as `explain` says, its chunks found in `file` where that is the run's.
    pub(super) fn of(run: RunId, explain: &ChunksExplain, place: &Placed, file: Option<&FilePicture>) -> Self {
        let boxes = explain
            .groups
            .iter()
            .filter(|g| g.chunks > 0)
            .map(|g| {
                let end = g.one.as_ref().map_or(g.ticks.1, |c| c.latest_end.max(g.ticks.1));
                TimeBox {
                    items: g.ordinals,
                    ticks: place.ticks((g.ticks.0, end)),
                    blocks: g.chunks,
                    bytes: g.bytes,
                    states: g.states,
                    chunk: file.and_then(|f| f.index_of(g.ordinals.0)),
                }
            })
            .collect();
        let open = explain.open.map(|(items, a, b)| OpenItems { items, ticks: place.ticks((a, b)) });
        Self {
            run,
            boxes,
            open,
            dropped: Vec::new(),
            pruned: false,
            failed: None,
        }
    }

    /// From the first tick anything of it is at to the last; None for an empty one.
    pub fn extent(&self) -> Option<(i64, i64)> {
        let boxes = self.boxes.iter().map(|b| b.ticks);
        let all = boxes.chain(self.open.map(|o| o.ticks)).chain(self.dropped.iter().copied());
        all.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }
}

/// A grid's chunks over time and its first fixed axis of several tiles: the bytes a cell takes, chunk by chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct TileMap {
    /// The axis' name, as its definition gives it.
    pub axis: String,
    /// The coordinates of the axis' first cell and its last, with their unit.
    pub ends: [String; 2],
    /// From the first time step to the last, on the lane's clock.
    pub ticks: (i64, i64),
    /// Its chunks.
    pub chunks: usize,
    /// Rows, from the axis' first cells.
    pub rows: usize,
    /// Bytes a cell, [`TILE_MAP_COLUMNS`] a row; 0 where there is no chunk. Where chunks share a place, the most.
    pub bytes_a_cell: Vec<f32>,
}

impl TileMap {
    /// The map of `index`; None for a grid of one tile on every axis, whose chunks along time say it all.
    pub(super) fn of(index: &GridIndex, place: &Placed) -> Option<Self> {
        let shape = index.shape();
        let (at, tiles) = shape.layout.tiles().iter().copied().enumerate().find(|(_, n)| *n > 1)?;
        let axis = shape.axes.get(at)?;
        let ticks = place.ticks(index.ticks()?);
        let rows = (tiles as usize).min(TILE_MAP_ROWS_MAX);
        let mut bytes_a_cell = vec![0f32; rows * TILE_MAP_COLUMNS];
        let wide = i128::from(ticks.1) - i128::from(ticks.0) + 1;
        let column = |t: i64| {
            let c = (i128::from(t) - i128::from(ticks.0)).clamp(0, wide - 1) * TILE_MAP_COLUMNS as i128 / wide;
            usize::try_from(c).unwrap_or(0).min(TILE_MAP_COLUMNS - 1)
        };
        let mut chunks = 0;
        for (tile, c) in index.cell_chunks() {
            chunks += 1;
            let (Some(coord), Some(cells)) = (tile.as_slice().get(at), shape.layout.tile_cells(&tile)) else {
                continue;
            };
            let row = *coord as usize * rows / tiles as usize;
            let cells = c.count.saturating_mul(cells).max(1);
            #[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss, reason = "a shade of a figure")]
            let density = (f64::from(c.len) / cells as f64) as f32;
            let (a, b) = place.ticks((c.first_tick, c.last_tick));
            let from = row * TILE_MAP_COLUMNS;
            let cells = bytes_a_cell.get_mut(from + column(a)..=from + column(b));
            for held in cells.into_iter().flatten() {
                *held = held.max(density);
            }
        }
        Some(Self {
            axis: axis.name.clone(),
            ends: heatmap::axis_ends(axis),
            ticks,
            chunks,
            rows,
            bytes_a_cell,
        })
    }
}
