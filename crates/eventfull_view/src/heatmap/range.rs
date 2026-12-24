//! A heat-map lane's range of levels: where its colours start and end, folded from the statistics of a grid's tiles and
//! kept on while the grid grows.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, GridIndex, PieceSources};
use eventfull_time::{Clock, Ticks};
use ww_tape::piece::ChainEnd;
use ww_tape::{Element, ElementDesc};

use super::{HeatmapError, HeatmapLane, LevelRange, LevelScale, LevelSpan, LevelsShown, axis_of, holds_counts, holds_levels, strip};

/// Summary nodes along a grid's time at least whose means set the levels' floor ([range_of]).
const FLOOR_NODES: u64 = 64;
/// Decibels the mean level of noise lies below the level of its mean power: 10·γ/ln 10, γ Euler's constant, for the
/// exponentially distributed powers of a periodogram of Gaussian noise. A grid of levels keeps their mean, which this
/// raises to the floor a grid of the same powers gives ([range_of]). An average of frames spreads less: its floor
/// lies up to this much higher than its powers' would.
const MEAN_LEVEL_BELOW_POWER_DB: f64 = 2.506_8;
/// Time steps a mean is over where a grid has no summary level yet, in groups from its step 0: short, so a loud moment
/// raises the few it lies in, and the same whichever chunks its writer cut (TL-371).
const GROUP_STEPS: u64 = 4;
/// Tiles read cell by cell at most, where every node of a grid holds silence, for the floor of the levels between it.
const SILENT_TILES_MAX: usize = 64;
/// The least data a growing grid's range moves its own width in: 3 dB a second of 60 dB, a drift the eye doesn't take
/// for a jump.
const MOVE_TIME: Duration = Duration::from_secs(20);
/// 2^64 over the golden ratio: the factor of a multiplicative hash that spreads numbers in a row evenly.
const HASH_FACTOR: u64 = 0x9E37_79B9_7F4A_7C15;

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
    /// Decibels the colours span at least, or a narrower span set in [Self::levels] (TL-368): the range of a grid of
    /// noise alone goes on above the loudest, so the noise stays dark. [LEAST_SPAN_DEFAULT] by default; None spans the
    /// levels held, however few. A grid off decibels takes a share of its greatest value instead.
    pub least: Option<LevelSpan>,
}

/// The least span [HeatmapFloor] takes by default: 60 dB, sound from a room's noise to its loud parts.
pub const LEAST_SPAN_DEFAULT: LevelSpan = LevelSpan::new(60);

/// The percentile [HeatmapFloor] takes by default: the 5th.
pub const FLOOR_PERCENTILE_DEFAULT: f64 = 5.0;

impl Default for HeatmapFloor {
    fn default() -> Self {
        Self {
            percentile: FLOOR_PERCENTILE_DEFAULT,
            levels: LevelsShown::All,
            least: Some(LEAST_SPAN_DEFAULT),
        }
    }
}

/// The minimum, maximum and means a grid's levels' range is taken from ([range_of]), kept for the grid's next index:
/// one that holds more of the same steps folds on from them.
#[derive(Debug, Clone, Default)]
pub(super) struct RangeFold {
    /// The grid, a track of a run, and its steps folded; None before a fold
    grid: Option<(TrackId, Option<RunId>)>,
    items: Range<u64>,
    /// The summary level the means are of; None for groups of [GROUP_STEPS] of the cells
    level: Option<u8>,
    lo: f64,
    hi: f64,
    /// The lowest value that has a level: of the cells, or of the nodes without a cell of no level
    lowest: f64,
    /// Each node's or group's mean, by the first cell of its tile and its first step
    means: BTreeMap<(u32, u64), Mean>,
    /// The groups of steps folded, by the same: a chunk may end within one, the next goes on with it
    groups: BTreeMap<(u32, u64), Held>,
    /// The nodes with cells of no level beside others, by the same: their stored mean takes those in
    silent: BTreeMap<(u32, u64), Silent>,
    /// The first step of each tile's last node or chunk, by the tile's first cell: a refresh may make it longer
    last: BTreeMap<u32, u64>,
    /// The last range given of the grid, for which floor, and the tick of its last step then; None before one that
    /// took levels
    shown: Option<Shown>,
}

/// A range given of a grid, and what it was given for.
#[derive(Debug, Clone, Copy)]
struct Shown {
    range: LevelRange,
    floor: HeatmapFloor,
    to: i64,
}

/// The mean of a node's or a group's cells that hold a level.
#[derive(Debug, Clone, Copy)]
struct Mean {
    value: f64,
    /// Its weight among the others: the share of the cells it is of, so one faint step beside silence says little
    share: f64,
    /// Its tile is whole, not cut by the grid's edge
    whole: bool,
}

/// A node with cells of no level beside others.
#[derive(Debug, Clone)]
struct Silent {
    /// The cells of its tile, and its time steps
    cells: Range<u32>,
    items: Range<u64>,
    whole: bool,
    /// Its cells were read, and the mean of those that hold a level
    read: bool,
    mean: Option<Mean>,
}

/// The cells that hold a level, those over a value of none: their sum and how many of how many.
#[derive(Debug, Clone, Copy, Default)]
struct Held {
    sum: f64,
    held: usize,
    cells: usize,
}

impl Held {
    fn add(&mut self, values: &[f64], none: f64) {
        for v in values.iter().filter(|v| **v > none) {
            self.sum += v;
            self.held += 1;
        }
        self.cells += values.len();
    }

    #[expect(clippy::cast_precision_loss, reason = "a mean's count of cells")]
    fn mean(self, scale: f64, whole: bool) -> Option<Mean> {
        (self.held > 0).then(|| Mean {
            value: self.sum * scale / self.held as f64,
            share: self.held as f64 / self.cells as f64,
            whole,
        })
    }
}

/// How a grid's values are folded: what they are worth, and the value at and under which a cell holds no level.
#[derive(Debug, Clone, Copy)]
struct Values {
    scale: f64,
    /// Digital silence: an i16 grid of levels' least value (eventfull_spectrogram's `level_of`), read as a level it gave
    /// the range -3277.8 to -3276.8 dB; minus infinity of other levels; 0 of a power
    none: f64,
    /// Cells across a whole tile
    tile: u32,
}

impl Values {
    /// How the values of grid `index` read, its tiles `tile` cells.
    fn of(index: &GridIndex, tile: u32) -> Self {
        let scale = index.shape().scale.to_f64();
        let none_at = match (holds_levels(index.shape()), index.shape().shape.element == ElementDesc::of(Element::I16)) {
            (true, true) => f64::from(i16::MIN),
            (true, false) => f64::NEG_INFINITY,
            (false, _) => 0.0,
        };
        Self { scale, none: none_at, tile }
    }
}

impl RangeFold {
    /// Ready to fold grid `grid` over `index` at summary level `level`: on from the steps folded before where `index`
    /// holds more of them at the same level, else from none. The first step whose nodes or chunks are read.
    fn renew(&mut self, grid: (TrackId, Option<RunId>), index: &GridIndex, level: Option<u8>) -> u64 {
        let items = index.items();
        let on = self.grid == Some(grid) && self.level == level && items.start == self.items.start && items.end >= self.items.end;
        if !on {
            let shown = self.shown.filter(|_| self.grid == Some(grid));
            *self = Self {
                shown,
                grid: Some(grid),
                level,
                lo: f64::INFINITY,
                hi: f64::NEG_INFINITY,
                lowest: f64::INFINITY,
                ..Self::default()
            };
        }
        self.items = items.clone();
        let from = self.last.values().min().copied().unwrap_or(items.start);
        if level.is_some() {
            return from;
        }
        // whole groups are summed again: one may have begun in the chunk before
        let from = from - from % GROUP_STEPS;
        self.groups.retain(|(_, step), _| *step < from);
        from.max(items.start)
    }

    /// Takes in the node or chunk of `items` of the tile of `cells`, its values from `min` to `max`; false where none has a level.
    fn bounds(&mut self, (min, max): (f64, f64), (cells, items): (&Range<u32>, &Range<u64>), of: Values) -> bool {
        let last = self.last.entry(cells.start).or_insert(items.start);
        *last = (*last).max(items.start);
        // a grid of zeros still spans from 0: a power without a level, no level of an i16
        if max > of.none || of.none == 0.0 {
            self.lo = self.lo.min(min * of.scale);
            self.hi = self.hi.max(max * of.scale);
        }
        if min > of.none {
            self.lowest = self.lowest.min(min * of.scale);
        }
        max > of.none
    }

    /// Takes in a summary node, its cells summing to `sum`.
    fn node(&mut self, bounds: (f64, f64), sum: f64, (cells, items): (Range<u32>, Range<u64>), of: Values) {
        if !self.bounds(bounds, (&cells, &items), of) {
            return;
        }
        let (key, whole) = ((cells.start, items.start), cells.end - cells.start >= of.tile);
        // a refresh may have made it longer, by silence too
        self.means.remove(&key);
        self.silent.remove(&key);
        if bounds.0 > of.none {
            #[expect(clippy::cast_precision_loss, reason = "a mean's count of cells")]
            let count = u64::from(cells.end - cells.start).saturating_mul(items.end - items.start) as f64;
            let value = sum * of.scale / count;
            self.means.insert(key, Mean { value, share: 1.0, whole });
        } else {
            self.silent.insert(key, Silent { cells, items, whole, read: false, mean: None });
        }
    }

    /// Takes in a chunk's `values`, their means by groups of steps from step `from` on: those before it are summed.
    fn chunk(&mut self, values: &[f64], (cells, items): (Range<u32>, Range<u64>), (from, of): (u64, Values)) {
        let bounds = values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
        self.bounds(bounds, (&cells, &items), of);
        let held = values.iter().filter(|v| **v > of.none).fold(f64::INFINITY, |a, v| a.min(*v));
        self.lowest = self.lowest.min(held * of.scale);
        let whole = cells.end - cells.start >= of.tile;
        let steps = values.chunks(cells.len().max(1)).zip(items);
        for (step, at) in steps.filter(|(_, at)| *at >= from) {
            let key = (cells.start, at - at % GROUP_STEPS);
            let group = self.groups.entry(key).or_default();
            group.add(step, of.none);
            if let Some(mean) = group.mean(of.scale, whole) {
                self.means.insert(key, mean);
            }
        }
    }

    /// Reads the cells of nodes that hold silence where no whole tile's node is free of it: [SILENT_TILES_MAX] of them at
    /// most, picked by a hash of where they lie, so they spread over the grid and a grown one keeps most of those read.
    /// The blocks read.
    fn read_silent<P: PieceSources>(&mut self, chain: &ChainReader<P>, index: &GridIndex, of: Values) -> Result<usize, HeatmapError> {
        if self.means.values().any(|m| m.whole) {
            return Ok(0);
        }
        let whole = self.silent.values().any(|s| s.whole);
        let mut picked: Vec<_> = self.silent.iter_mut().filter(|(_, s)| s.whole == whole).collect();
        picked.sort_by_key(|((cell, step), _)| ((u64::from(*cell) << 32) ^ step).wrapping_mul(HASH_FACTOR));
        let mut blocks = 0;
        for (_, node) in picked.into_iter().take(SILENT_TILES_MAX).filter(|(_, s)| !s.read) {
            let Silent { cells, items, .. } = node.clone();
            let ticks = index.tick_of(items.start).zip(index.tick_of(items.end.saturating_sub(1)));
            let Some((from, to)) = ticks else { continue };
            let mut held = Held::default();
            let time = from..to.saturating_add(1);
            let visit = strip::read_cells(chain, index, (time, std::slice::from_ref(&cells), 0), &mut |(first, _), across, values| {
                let steps = values.chunks(across.len().max(1)).zip(first..);
                for (step, _) in steps.filter(|(_, at)| items.contains(at)) {
                    held.add(step, of.none);
                }
            })?;
            blocks += visit.blocks;
            (node.read, node.mean) = (true, held.mean(of.scale, node.whole));
        }
        Ok(blocks)
    }

    /// The range `bare` as its lane shows it: at least as wide as `floor` asks, and of a grid still `growing` near the
    /// range shown before (TL-369). It opens at once to a value past its ends where its ends are the grid's; a floor
    /// that is an average, and an end drawing in, move at most their width in [MOVE_TIME] of data.
    fn shown(&mut self, bare: LevelRange, floor: HeatmapFloor, (to, clock, growing): (i64, &Clock, bool)) -> LevelRange {
        let mut range = bare;
        let before = self.shown.filter(|s| growing && s.floor == floor && s.range.scale == bare.scale);
        if let Some(Shown { range: was, to: then, .. }) = before {
            let seconds = clock.seconds(Ticks(to.saturating_sub(then))).map_or(0.0, |s| s.get().to_f64());
            let step = (seconds / MOVE_TIME.as_secs_f64()).clamp(0.0, 1.0) * (was.hi - was.lo);
            // every level the grid holds, or a grid's least value: the end is a value held
            let held = floor.levels == LevelsShown::All || bare.scale == LevelScale::Linear;
            range.lo = if held {
                bare.lo.min(was.lo + step)
            } else {
                bare.lo.clamp(was.lo - step, was.lo + step)
            };
            range.hi = bare.hi.max(was.hi - step);
        }
        let span = floor.levels.span();
        let range = range.at_least(floor.least, span);
        // the span set holds where the top rose
        let range = range.hull(range, span);
        self.shown = Some(Shown { range, floor, to });
        range
    }

    /// The range of a grid of levels.
    fn levels(&self, floor: HeatmapFloor) -> Option<LevelRange> {
        let lo = if floor.levels == LevelsShown::All {
            self.lowest
        } else {
            percentile(&mut self.floor_means(), floor.percentile) + MEAN_LEVEL_BELOW_POWER_DB
        };
        LevelRange::of_levels(lo, self.hi, floor.levels.span())
    }

    /// The range of a grid of powers, or of values of which some lie below zero.
    fn powers(&self, floor: HeatmapFloor) -> Option<LevelRange> {
        let mean = percentile(&mut self.floor_means(), floor.percentile);
        let lo = if self.lo < 0.0 {
            self.lo
        } else if floor.levels == LevelsShown::All && self.lowest.is_finite() {
            self.lowest
        } else if mean.is_finite() {
            mean.max(self.lo)
        } else {
            self.lo
        };
        LevelRange::of_stats(lo, self.hi, floor.levels.span())
    }

    /// Whether the group `key` and those before and after it hold no silence: a frame over a silence's edge is quieter
    /// than the sound beside it, and never the floor.
    fn apart(&self, (cell, step): (u32, u64)) -> bool {
        let free = |step: u64| self.groups.get(&(cell, step)).is_none_or(|g| g.held == g.cells);
        let near = [step.checked_sub(GROUP_STEPS), Some(step), step.checked_add(GROUP_STEPS)];
        self.groups.contains_key(&(cell, step)) && near.into_iter().flatten().all(free)
    }

    /// The means the floor is a percentile of, each with its weight: of nodes free of silence where a whole tile has
    /// one, else those read cell by cell too; of whole tiles where one is among them. Of groups, those away from silence
    /// ([Self::apart]) where a whole tile has one.
    fn floor_means(&self) -> Vec<(f64, f64)> {
        let apart = |(key, m): &(&(u32, u64), &Mean)| m.whole && self.apart(**key);
        let means: Vec<(f64, f64)> = self.means.iter().filter(apart).map(|(_, m)| (m.value, m.share)).collect();
        if !means.is_empty() {
            return means;
        }
        let clean = self.means.values().any(|m| m.whole);
        let read = self.silent.values().filter(|_| !clean).filter_map(|s| s.mean.as_ref());
        let means: Vec<&Mean> = self.means.values().chain(read).collect();
        let whole = means.iter().any(|m| m.whole);
        means.iter().filter(|m| m.whole == whole).map(|m| (m.value, m.share)).collect()
    }
}

/// The levels' range of grid `index`, kept in `lane` while the grid's index and `floor` are the same: up to its
/// maximum, down to its lowest level, or unless all are shown to the floor's percentile of its whole tiles' mean
/// levels; down to its minimum where a value is below zero; of a grid of counts, from none. The means are those of the
/// coarsest summary level with [FLOOR_NODES] nodes along the grid's time: a mean over a longer stretch takes in every transient's power, never the floor's. Of a grid
/// of levels a tile's mean level is raised by [MEAN_LEVEL_BELOW_POWER_DB]: the level of the mean power of the same
/// cells. Digital silence is no level: a cell of it ([Values::none]) stays out of the bounds, the means and the
/// percentile. A summary node holding some keeps no count of it, so only nodes free of it count where one is, else some
/// of the others are read cell by cell ([RangeFold::read_silent]). A grid without a summary level yet takes the means of
/// each [GROUP_STEPS] of its tiles; one without a cell or a level, [LevelRange::default]'s span in its own scale.
pub(super) fn range_of<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, index): (TrackId, &Arc<GridIndex>),
    lane: &mut HeatmapLane,
    (floor, clock): (HeatmapFloor, &Clock),
) -> Result<LevelRange, HeatmapError> {
    if let Some(k) = &lane.kept
        && Arc::ptr_eq(&k.index, index)
        && k.floor == floor
    {
        return Ok(k.range);
    }
    let (of, blocks) = fold_grid(chain, (track, index), &mut lane.fold)?;
    lane.range_blocks = blocks;
    let (holds_levels, counts) = (holds_levels(index.shape()), holds_counts(index.shape()));
    if holds_levels || lane.fold.lo >= 0.0 {
        lane.range_blocks += lane.fold.read_silent(chain, index, of)?;
    }
    let bare = match (holds_levels, counts) {
        (_, true) => LevelRange::of_counts(lane.fold.hi),
        (true, _) => lane.fold.levels(floor),
        (false, _) => lane.fold.powers(floor),
    };
    let Some((bare, (_, to))) = bare.zip(index.ticks()) else {
        return Ok(empty_range(index));
    };
    let growing = chain.end() == ChainEnd::Unclosed;
    Ok(lane.fold.shown(bare, floor, (to, clock, growing)))
}

/// The range of grid `index` while it holds no cell or no level.
fn empty_range(index: &GridIndex) -> LevelRange {
    if holds_levels(index.shape()) {
        LevelRange { scale: LevelScale::Levels, ..LevelRange::default() }
    } else if holds_counts(index.shape()) {
        LevelRange { scale: LevelScale::Linear, lo: 0.0, hi: 1.0 }
    } else {
        LevelRange::default()
    }
}

/// Folds what grid `index` holds past `fold`'s: its nodes, or its chunks where it has no summary level yet. Answers how
/// its values read and the blocks fetched.
fn fold_grid<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, index): (TrackId, &Arc<GridIndex>),
    fold: &mut RangeFold,
) -> Result<(Values, usize), HeatmapError> {
    let steps = index.items().end.saturating_sub(index.items().start);
    let levels = || index.summary_levels();
    let (axis, _) = axis_of(index)?;
    let of = Values::of(index, axis.tile_extent.0);
    // the minimum and the maximum are the same at every level
    let level = levels()
        .filter(|(_, shift)| steps >> shift >= FLOOR_NODES)
        .last()
        .or_else(|| levels().next())
        .map(|(l, _)| l);
    let from = fold.renew((track, chain.described().id), index, level);
    // the nodes and chunks from the first step of each tile's last: one a refresh made longer replaces its mean
    let time = index.tick_of(from).unwrap_or(i64::MIN)..i64::MAX;
    let all = 0..axis.extent.0;
    let box_ = std::slice::from_ref(&all);
    let visit = if let Some(level) = level {
        chain.grid_nodes(index, time, box_, level, |n| {
            if let (Some(c), [cells]) = (n.stats.channels.first(), n.cells) {
                let place = (cells.clone(), n.first_item..n.first_item.saturating_add(n.items));
                fold.node((c.min[0].as_f64(), c.max[0].as_f64()), c.sum[0], place, of);
            }
        })?
    } else {
        // no summary tree is placed before a piece's cut or the run's close: a live grid's first piece
        strip::read_cells(chain, index, (time, box_, 0), &mut |(first, count), cells, values| {
            fold.chunk(values, (cells, first..first.saturating_add(count)), (from, of));
        })?
    };
    Ok((of, visit.blocks))
}

/// The `p`th percentile of `values`, each with its weight, by nearest rank, NaN left out: the least value at least `p`
/// percent of the weight is no greater than. NaN without one.
fn percentile(values: &mut Vec<(f64, f64)>, p: f64) -> f64 {
    values.retain(|(v, _)| !v.is_nan());
    values.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let rank = p.clamp(0.0, 100.0) / 100.0 * values.iter().map(|(_, w)| w).sum::<f64>();
    let mut held = 0.0;
    let at = values.iter().find(|(_, w)| {
        held += w;
        held >= rank
    });
    at.or(values.last()).map_or(f64::NAN, |(v, _)| *v)
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn a_percentile_is_a_value_by_nearest_rank() {
        let mut v: Vec<(f64, f64)> = (1..=20).rev().map(f64::from).chain([f64::NAN]).map(|v| (v, 1.0)).collect();
        assert_eq!(percentile(&mut v, 5.0), 1.0, "the 1st of 20");
        assert_eq!(percentile(&mut v, 6.0), 2.0, "the 2nd: 1.2 rounds up");
        assert_eq!(percentile(&mut v, 50.0), 10.0);
        assert_eq!((percentile(&mut v, 0.0), percentile(&mut v, 100.0), percentile(&mut v, 250.0)), (1.0, 20.0, 20.0));
        assert!(percentile(&mut vec![(f64::NAN, 1.0)], 5.0).is_nan(), "none");
        assert_eq!(percentile(&mut vec![(1.0, 0.2), (2.0, 4.0), (3.0, 1.0)], 5.0), 2.0, "a light value is passed over");
    }
}
