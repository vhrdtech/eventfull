//! A track's chunks along time: a strip of boxes for each run it is made of, and a grid's chunks over its axis.

use eventfull_core::RunId;
use eventfull_store::{ChunksExplain, GridIndex, LayerPlace, ResidencyColumn};
use eventfull_time::{Rounding, Tick, TickSpan};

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
    /// `a` to `b` on the lane's clock, without what no segment of the map holds. Where none holds any of it: the place
    /// next to it that one does.
    pub(super) fn ticks(&self, (a, b): (i64, i64)) -> (i64, i64) {
        let b = b.max(a);
        let Some(place) = &self.0 else { return (a, b) };
        let hull = TickSpan::new(Tick(a), Tick(b)).and_then(|s| place.map().image(s).hull);
        if let Some(on) = hull {
            return (on.start().0, on.end().0);
        }
        let segments = place.map().segments();
        let after = segments.iter().find(|s| s.a0().0 > a).map(eventfull_time::MapSegment::b0);
        let end = || segments.last().and_then(|s| s.map_line(s.a1()?, Rounding::Ceil));
        let at = after.or_else(end).map_or_else(|| place.bound(a), |t| t.0);
        (at, at)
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
    /// The latest end of any of its items, on the lane's clock: a box of several chunks ends where its last item starts.
    pub until: Option<i64>,
    /// Stretches whose items a memory bound dropped, on the lane's clock.
    pub dropped: Vec<(i64, i64)>,
    /// Whether the run's payloads were pruned: its stream file keeps the times alone.
    pub pruned: bool,
    /// Why the run did not read; it has no boxes then.
    pub failed: Option<String>,
}

impl TimeStrip {
    /// A strip of nothing.
    pub(super) fn empty(run: RunId) -> Self {
        Self {
            run,
            boxes: Vec::new(),
            open: None,
            until: None,
            dropped: Vec::new(),
            pruned: false,
            failed: None,
        }
    }

    /// A strip that says why its run did not read.
    pub(super) fn failed(run: RunId, why: String) -> Self {
        Self { failed: Some(why), ..Self::empty(run) }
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
        Self { boxes, open, ..Self::empty(run) }
    }

    /// From the first tick anything of it is at to the last; None for an empty one.
    pub fn extent(&self) -> Option<(i64, i64)> {
        let boxes = self.boxes.iter().map(|b| b.ticks);
        let all = boxes.chain(self.open.map(|o| o.ticks)).chain(self.dropped.iter().copied());
        let (from, to) = all.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
        Some((from, self.until.map_or(to, |t| t.max(to))))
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
        let mut list = index.cell_chunks().peekable();
        while let Some((tile, c)) = list.next() {
            chunks += 1;
            // the last step reaches to the next chunk's first one, where the steps go on
            let next = list.peek().filter(|(t, n)| *t == tile && n.first_item == c.end_item());
            let last = next.map_or(c.last_tick, |(_, n)| c.last_tick.max(n.first_tick.saturating_sub(1)));
            let (Some(coord), Some(cells)) = (tile.as_slice().get(at), shape.layout.tile_cells(&tile)) else {
                continue;
            };
            let row = *coord as usize * rows / tiles as usize;
            let cells = c.count.saturating_mul(cells).max(1);
            #[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss, reason = "a shade of a figure")]
            let density = (f64::from(c.len) / cells as f64) as f32;
            let (a, b) = place.ticks((c.first_tick, last));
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eventfull_store::ChunkGroup;
    use eventfull_time::{ClockKey, ClockMap, MapSegment};
    use ww_tape::Ratio64;

    use super::*;

    const RUN: RunId = RunId { record: [0; 16], nonce: 0 };

    /// A map over ticks 0 to 100 alone, two ticks a tick from 1000 on.
    fn short_map() -> Placed {
        let slope = Ratio64::new(2, 1).expect("a slope");
        let s = MapSegment::new(Tick(0), Some(Tick(100)), Tick(1_000), slope, 0).expect("a segment");
        let map = ClockMap::new(ClockKey(1), ClockKey(2), vec![s]).expect("a map");
        Placed(Some(LayerPlace::new(Arc::new(map))))
    }

    #[test]
    fn what_a_map_does_not_hold_is_left_out() {
        let place = short_map();
        assert_eq!(place.ticks((10, 20)), (1_020, 1_040));
        assert_eq!(place.ticks((90, 150)), (1_180, 1_200), "not to the end of all ticks");
        assert_eq!(place.ticks((-50, 10)), (1_000, 1_020));
        assert_eq!(place.ticks((120, 150)), (1_200, 1_200), "past the map: at its end");
        assert_eq!(place.ticks((-50, -10)), (1_000, 1_000), "before it: at its start");
        assert_eq!(Placed::default().ticks((3, 7)), (3, 7));
    }

    /// Chunks drawn as one box end at their last start, but the axis reaches the end of the longest item.
    #[test]
    fn the_axis_reaches_the_latest_end() {
        let group = ChunkGroup {
            column: 0,
            chunks: 2,
            ordinals: (0, 20),
            ticks: (5, 90),
            items: 20,
            bytes: 100,
            sources: (0, 0),
            states: ResidencyColumn::default(),
            held_bytes: 0,
            sums_bytes: 0,
            one: None,
        };
        let explain = ChunksExplain { groups: vec![group], ..ChunksExplain::default() };
        let mut strip = TimeStrip::of(RUN, &explain, &Placed::default(), None);
        assert_eq!(strip.extent(), Some((5, 90)));
        strip.until = Some(400);
        assert_eq!(strip.extent(), Some((5, 400)));
        assert_eq!(TimeStrip { until: Some(400), ..TimeStrip::empty(RUN) }.extent(), None);
    }
}
