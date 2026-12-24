//! A heat-map lane's range of levels: where its colours start and end, folded from the statistics of a grid's tiles and
//! kept on while the grid grows.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, GridIndex, PieceSources};
use ww_tape::{Element, ElementDesc};

use super::{HeatmapError, HeatmapLane, LevelRange, LevelScale, LevelsShown, axis_of, holds_counts, holds_levels, strip};

/// Summary nodes along a grid's time at least whose means set the levels' floor ([range_of]).
const FLOOR_NODES: u64 = 64;
/// Decibels the mean level of noise lies below the level of its mean power: 10·γ/ln 10, γ Euler's constant, for the
/// exponentially distributed powers of a periodogram of Gaussian noise. A grid of levels keeps their mean, which this
/// raises to the floor a grid of the same powers gives ([range_of]). An average of frames spreads less: its floor
/// lies up to this much higher than its powers' would.
const MEAN_LEVEL_BELOW_POWER_DB: f64 = 2.506_8;

/// Where a heat-map lane's levels' range starts.
///
/// By default it starts at the grid's lowest level: every level the data holds has a colour of its own. Else it starts
/// at the average of the quietest area, a low percentile of the grid's whole tiles' mean levels: the noise floor. With
/// a span set it starts that far below the top if that is higher. A tile cut short by the grid's edge is left out: one bin wide, its mean wanders far from the floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeatmapFloor {
    /// The percentile of the tiles' mean levels the range starts at unless it shows all, 0 the lowest to 100 the highest:
    /// [FLOOR_PERCENTILE_DEFAULT] by default.
    pub percentile: f64,
    /// Which levels have colours of their own (TL-294).
    pub levels: LevelsShown,
}

/// The percentile [HeatmapFloor] takes by default: the 5th.
pub const FLOOR_PERCENTILE_DEFAULT: f64 = 5.0;

impl Default for HeatmapFloor {
    fn default() -> Self {
        Self { percentile: FLOOR_PERCENTILE_DEFAULT, levels: LevelsShown::All }
    }
}

/// The minimum, maximum and means a grid's levels' range is taken from ([range_of]), kept for the grid's next index:
/// one that holds more of the same steps folds on from them.
#[derive(Debug, Clone, Default)]
pub(super) struct RangeFold {
    /// The grid, a track of a run, and its steps folded; None before a fold
    grid: Option<(TrackId, Option<RunId>)>,
    items: Range<u64>,
    /// The summary level the means are of; None for the tiles' chunks as written
    level: Option<u8>,
    lo: f64,
    hi: f64,
    /// The lowest value that has a level: of the nodes and chunks without a cell of no power
    lowest: f64,
    /// Each node's or chunk's mean by the first cell of its tile and its first step, and whether its tile is whole
    means: BTreeMap<(u32, u64), (f64, bool)>,
    /// The first step of each tile's last node or chunk, by the tile's first cell: a refresh may make it longer
    last: BTreeMap<u32, u64>,
}

impl RangeFold {
    /// Ready to fold grid `grid` over `index` at summary level `level`: on from the steps folded before where `index`
    /// holds more of them at the same level, else from none. The first step whose nodes or chunks are read.
    fn renew(&mut self, grid: (TrackId, Option<RunId>), index: &GridIndex, level: Option<u8>) -> u64 {
        let items = index.items();
        let on = self.grid == Some(grid) && self.level == level && items.start == self.items.start && items.end >= self.items.end;
        if !on {
            *self = Self {
                grid: Some(grid),
                level,
                lo: f64::INFINITY,
                hi: f64::NEG_INFINITY,
                lowest: f64::INFINITY,
                ..Self::default()
            };
        }
        self.items = items.clone();
        self.last.values().min().copied().unwrap_or(items.start)
    }
}

/// The levels' range of grid `index`, kept in `lane` while the grid's index and `floor` are the same: up to its
/// maximum, down to its lowest level, or unless all are shown to the floor's percentile of its whole tiles' mean
/// levels; down to its minimum where a value is below zero; of a grid of counts, from none. The means are those of the
/// coarsest summary level with [FLOOR_NODES] nodes along the grid's time: a mean over a longer stretch takes in every transient's power, never the floor's. Of a grid
/// of levels a tile's mean level is raised by [MEAN_LEVEL_BELOW_POWER_DB]: the level of the mean power of the same
/// cells; a node or block whose maximum is an i16 grid's least value, no power (eventfull_spectrogram's `level_of`),
/// holds no level and is left out, and one whose minimum is it doesn't say its lowest level. A grid without a summary
/// level yet takes the means of its chunks' tiles; one without a cell or a level, [LevelRange::default]'s span in its own scale.
pub(super) fn range_of<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, index): (TrackId, &Arc<GridIndex>),
    lane: &mut HeatmapLane,
    floor: HeatmapFloor,
) -> Result<LevelRange, HeatmapError> {
    if let Some(k) = &lane.kept
        && Arc::ptr_eq(&k.index, index)
        && k.floor == floor
    {
        return Ok(k.range);
    }
    let holds_levels = holds_levels(index.shape());
    let counts = holds_counts(index.shape());
    let none = if holds_levels {
        LevelRange { scale: LevelScale::Levels, ..LevelRange::default() }
    } else if counts {
        LevelRange { scale: LevelScale::Linear, lo: 0.0, hi: 1.0 }
    } else {
        LevelRange::default()
    };
    let steps = index.items().end.saturating_sub(index.items().start);
    let levels = || index.summary_levels();
    let (axis, _) = axis_of(index)?;
    let (extent, tile) = (axis.extent.0, axis.tile_extent.0);
    // the minimum and the maximum are the same at every level
    let level = levels()
        .filter(|(_, shift)| steps >> shift >= FLOOR_NODES)
        .last()
        .or_else(|| levels().next())
        .map(|(l, _)| l);
    let fold = &mut lane.fold;
    let from = fold.renew((track, chain.described().id), index, level);
    // the nodes and chunks from the first step of each tile's last: one a refresh made longer replaces its mean
    let time = index.tick_of(from).unwrap_or(i64::MIN)..i64::MAX;
    let scale = index.shape().scale.to_f64();
    // the value of no power: digital silence, read as it is, gave the range -3277.8 to -3276.8 dB
    let no_power = (holds_levels && index.shape().shape.element == ElementDesc::of(Element::I16)).then_some(f64::from(i16::MIN));
    let mut add = |(min, max, sum): (f64, f64, f64), (first_cell, across): (u32, u32), (first, items): (u64, u64)| {
        let last = fold.last.entry(first_cell).or_insert(first);
        *last = (*last).max(first);
        if no_power == Some(max) {
            return;
        }
        fold.lo = fold.lo.min(min * scale);
        fold.hi = fold.hi.max(max * scale);
        // no power has no level: of a node holding some, the lowest level is not known
        if no_power != Some(min) && (holds_levels || min > 0.0) {
            fold.lowest = fold.lowest.min(min * scale);
        }
        #[expect(clippy::cast_precision_loss, reason = "a mean's count of cells")]
        let cells = u64::from(across).saturating_mul(items) as f64;
        if cells > 0.0 {
            fold.means.insert((first_cell, first), (sum * scale / cells, across >= tile));
        }
    };
    let all = 0..extent;
    let box_ = std::slice::from_ref(&all);
    let visit = if let Some(level) = level {
        chain.grid_nodes(index, time, box_, level, |n| {
            if let (Some(c), Some(cells)) = (n.stats.channels.first(), n.cells.first()) {
                let across = n.cells.iter().map(|r| r.end - r.start).product::<u32>();
                add((c.min[0].as_f64(), c.max[0].as_f64(), c.sum[0]), (cells.start, across), (n.first_item, n.items));
            }
        })?
    } else {
        // no summary tree is placed before a piece's cut or the run's close: a live grid's first piece
        strip::read_cells(chain, index, (time, box_, 0), &mut |(first, count), cells, values| {
            let (min, max) = values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
            add((min, max, values.iter().sum()), (cells.start, cells.end - cells.start), (first, count));
        })?
    };
    lane.range_blocks = visit.blocks;
    let fold = &lane.fold;
    if counts {
        return Ok(LevelRange::of_counts(fold.hi).unwrap_or(none));
    }
    // the mean of each whole tile's node or block, then of each where no tile is whole
    let any_whole = fold.means.values().any(|(_, whole)| *whole);
    let mut means: Vec<f64> = fold.means.values().filter(|(_, whole)| *whole == any_whole).map(|(m, _)| *m).collect();
    let (all, span) = (floor.levels == LevelsShown::All, floor.levels.span());
    let floor = percentile(&mut means, floor.percentile);
    if holds_levels {
        let lo = if all { fold.lowest } else { floor + MEAN_LEVEL_BELOW_POWER_DB };
        return Ok(LevelRange::of_levels(lo, fold.hi, span).unwrap_or(none));
    }
    let lo = if fold.lo < 0.0 {
        fold.lo
    } else if all && fold.lowest.is_finite() {
        fold.lowest
    } else if floor.is_finite() {
        floor.max(fold.lo)
    } else {
        fold.lo
    };
    Ok(LevelRange::of_stats(lo, fold.hi, span).unwrap_or(none))
}

/// The `p`th percentile of `values`, by nearest rank, NaN left out: the least value at least `p` percent of them are
/// no greater than. NaN without one.
fn percentile(values: &mut Vec<f64>, p: f64) -> f64 {
    values.retain(|v| !v.is_nan());
    let n = values.len();
    if n == 0 {
        return f64::NAN;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a rank among the values"
    )]
    let rank = ((p.clamp(0.0, 100.0) / 100.0 * n as f64).ceil() as usize).clamp(1, n);
    let (_, v, _) = values.select_nth_unstable_by(rank - 1, f64::total_cmp);
    *v
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn a_percentile_is_a_value_by_nearest_rank() {
        let mut v: Vec<f64> = (1..=20).rev().map(f64::from).chain([f64::NAN]).collect();
        assert_eq!(percentile(&mut v, 5.0), 1.0, "the 1st of 20");
        assert_eq!(percentile(&mut v, 6.0), 2.0, "the 2nd: 1.2 rounds up");
        assert_eq!(percentile(&mut v, 50.0), 10.0);
        assert_eq!((percentile(&mut v, 0.0), percentile(&mut v, 100.0), percentile(&mut v, 250.0)), (1.0, 20.0, 20.0));
        assert!(percentile(&mut vec![f64::NAN], 5.0).is_nan(), "none");
    }
}
