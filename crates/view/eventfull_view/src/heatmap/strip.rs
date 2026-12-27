//! A heat-map lane's levels by time step, kept between layouts (TL-231): a pan or a zoom draws what earlier layouts
//! read and reads only what its window adds, at most a budget of blocks a layout.
//!
//! A strip holds the levels of one kind and level of the grid's blocks at the lane's rows, a column per time step of
//! chunks or per summary node, in units of [UNIT_COLUMNS] columns. A read takes whole columns, slices of
//! [SLICE_COLUMNS] along time, drawn once each band of tiles across is read, its bands read over as many layouts as
//! the budget asks: a fill grows along time, never a band of low rows across the window first. A layout whose budget
//! ends before its window's units are read shows a coarser strip where they are not, and says it is pending.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{ChainReader, GridBlocks, GridIndex, GridValue, GridValues, GridVisit, PieceSources, StoreError};
use ww_tape::{Element, ElementDesc};

use super::{HeatmapError, LevelScale, lane_level};

/// Columns of a strip a unit holds: a strip is read and kept a unit at a time.
const UNIT_COLUMNS: u64 = 256;
/// Columns a read takes at least, in every row, and goes on by: a layout's budget may end within a unit.
const SLICE_COLUMNS: u64 = 8;
const _: () = assert!(UNIT_COLUMNS.is_multiple_of(SLICE_COLUMNS), "a unit holds whole slices");
/// Bands of tiles across a read takes at least, from the fixed axis' low end: a read of more blocks than a layout's
/// budget goes on over the next layouts, and draws its columns once whole.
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

    /// The time steps unit `u` of the strip spans.
    fn steps(&self, u: u64) -> Range<u64> {
        ((u * UNIT_COLUMNS) << self.shift)..(((u + 1) * UNIT_COLUMNS) << self.shift)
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

    /// The ticks of time steps `steps` the grid holds; None for none.
    fn ticks(&self, steps: &Range<u64>) -> Option<Range<i64>> {
        let held = self.index.items();
        let items = steps.start.max(held.start)..steps.end.min(held.end);
        let lo = self.index.tick_of(items.start).filter(|_| !items.is_empty())?;
        let hi = self.index.tick_of(items.end.checked_sub(1)?)?;
        Some(lo..hi.saturating_add(1))
    }

    /// The blocks of strip `key` a read of bands `bands` of time steps `steps` visits.
    fn blocks(&self, key: &StripKey, steps: &Range<u64>, bands: Range<usize>) -> usize {
        let cells = self.band(bands);
        self.ticks(steps)
            .filter(|_| !cells.is_empty())
            .map_or(0, |t| self.index.blocks_meeting(key.blocks, t, std::slice::from_ref(&cells)))
    }

    /// The cells as written of bands `bands` of tiles across.
    fn band(&self, bands: Range<usize>) -> Range<u32> {
        let tile = self.index.shape().layout.extents().first().map_or(self.extent, |(_, t)| *t).max(1);
        let tiles = self.extent.div_ceil(tile);
        #[expect(clippy::cast_possible_truncation, reason = "a band of tiles, below the tiles' count")]
        let at = |b: usize| (u64::from(tiles) * b as u64 / BANDS as u64) as u32;
        (at(bands.start) * tile).min(self.extent)..(at(bands.end) * tile).min(self.extent)
    }
}

/// A read of whole columns under way: its bands read over layouts while its blocks are past their budgets, its
/// columns drawn once every band is read.
#[derive(Debug, Clone)]
struct Job {
    /// The time steps read: from a unit's first not read on, to where [reach] ends.
    steps: Range<u64>,
    /// Bands read.
    bands: usize,
    /// The time steps every tile held when it started, from the first of a column: a job past them is let go at a
    /// new index whose blocks hold more of them.
    reached: u64,
    /// The grid's time steps when it started.
    held: u64,
    /// The ticks each column of the steps spans as read, lowest and highest, from the first's: put into its units'
    /// at the end.
    ticks: Vec<(i64, i64)>,
}

impl Job {
    /// A read of `steps` of strip `key` from the grid of `index`.
    fn new(key: &StripKey, steps: Range<u64>, index: &GridIndex) -> Self {
        let columns = key.columns(&steps);
        let count = usize::try_from(columns.end - columns.start).expect("a read's columns fit memory");
        let reached = (index.whole_end(key.blocks) >> key.shift) << key.shift;
        Self {
            steps,
            bands: 0,
            reached,
            held: index.items().end,
            ticks: vec![(i64::MAX, i64::MIN); count],
        }
    }
}

/// [UNIT_COLUMNS] columns of a strip.
#[derive(Debug, Clone)]
struct Unit {
    /// Levels, a column's rows after another's: NaN where none.
    levels: Vec<f32>,
    /// The ticks each column spans, lowest and highest; the lowest above the highest for a column without steps.
    ticks: Vec<(i64, i64)>,
    /// The time steps before which it is read from the grid's current index, in every row: a read goes on from there.
    next: u64,
    /// The time steps before which it holds every cell: a new index of more reads it again from there, the levels
    /// before kept.
    whole: u64,
    /// Blocks that met it and didn't read.
    unread: usize,
    /// The time steps every tile held when it was last read, from the first of a column.
    reached: u64,
    /// The grid's time steps when it was read: a new index of as many, and as many whole, adds nothing to it.
    held: u64,
    /// The layout that drew it last.
    used: u64,
}

impl Unit {
    /// A unit of `rows` rows from time step `first`, nothing read.
    fn new(rows: usize, first: u64) -> Self {
        let columns = usize::try_from(UNIT_COLUMNS).expect("a unit's columns fit memory");
        Self {
            levels: vec![f32::NAN; columns * rows],
            ticks: vec![(i64::MAX, i64::MIN); columns],
            next: first,
            whole: first,
            unread: 0,
            reached: 0,
            held: 0,
            used: 0,
        }
    }

    fn bytes(&self) -> usize {
        self.levels.len() * size_of::<f32>() + self.ticks.len() * size_of::<(i64, i64)>()
    }

    /// The time steps of `steps`, the unit's, it has yet to read of the grid's `held`: none once read.
    fn left(&self, steps: &Range<u64>, held: &Range<u64>) -> Range<u64> {
        self.next.max(steps.start).max(held.start)..steps.end.min(held.end)
    }

    /// Whether its column `column` of strip `key` is read in every row.
    fn covers(&self, key: &StripKey, column: u64) -> bool {
        column << key.shift < self.next
    }

    /// Ready to be read again from a new index past the steps it holds whole, its levels kept: a growing grid's unit
    /// read again from its first at each batch drew a staircase of empty tiles.
    fn stale(&mut self) {
        self.next = self.whole;
    }
}

#[derive(Debug, Clone)]
struct Strip {
    key: StripKey,
    units: BTreeMap<u64, Unit>,
    /// The read under way, its bands not all read yet.
    job: Option<Job>,
    /// The end of the time steps its last read could take whole: those every tile holds, or all the grid holds while
    /// a tile holds none.
    end: u64,
}

/// The strips of a lane's grid.
#[derive(Debug, Clone, Default)]
pub(super) struct Strips {
    /// The grid's track and run: another run's grid of the same track, a rerun or another file's, holds other cells
    /// under the same steps.
    grid: Option<(TrackId, Option<RunId>)>,
    /// The grid's time steps when last renewed.
    items: Range<u64>,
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
        } else if fresh {
            for s in &mut self.strips {
                // a reader refreshed by another run's writes gives a new index of the same steps: read on
                let reached = (index.whole_end(s.key.blocks) >> s.key.shift) << s.key.shift;
                s.job = s.job.take().filter(|j| j.steps.end <= j.reached || (j.reached, j.held) == (reached, items.end));
                for u in s.units.values_mut().filter(|u| u.next > u.whole && (u.reached, u.held) != (reached, items.end)) {
                    u.stale();
                }
            }
        }
        self.bytes = self.strips.iter().flat_map(|s| s.units.values()).map(Unit::bytes).sum();
        self.items = items;
        self.layouts += 1;
    }

    /// The time steps a read of strip `key` takes: those every tile holds, or all the grid holds while a tile holds
    /// none. The steps a tile holds past them are not read: their columns would lack its rows.
    fn held(&self, reading: &Reading<'_>, key: &StripKey) -> Range<u64> {
        let whole_end = reading.index.whole_end(key.blocks);
        self.items.start..if whole_end > self.items.start { whole_end } else { self.items.end }
    }

    /// The blocks of `columns` of strip `key` left to read, as many as a read of them visits.
    pub(super) fn left(&self, reading: &Reading<'_>, key: &StripKey, columns: &Range<u64>) -> usize {
        let held = self.held(reading, key);
        let strip = self.strips.iter().find(|s| s.key == *key);
        let left = |u: u64| {
            let steps = key.steps(u);
            let unit = strip.and_then(|s| s.units.get(&u));
            unit.map_or_else(|| steps.start.max(held.start)..steps.end.min(held.end), |unit| unit.left(&steps, &held))
        };
        units(columns).map(left).filter(|l| !l.is_empty()).map(|l| reading.blocks(key, &l, 0..BANDS)).sum()
    }

    /// Whether every unit of `columns` of strip `key` is read whole.
    pub(super) fn whole(&self, key: &StripKey, columns: &Range<u64>) -> bool {
        let Some(s) = self.strips.iter().find(|s| s.key == *key) else {
            return columns.is_empty();
        };
        let held = self.items.start..s.end;
        units(columns).all(|u| s.units.get(&u).is_some_and(|unit| unit.left(&key.steps(u), &held).is_empty()))
    }

    /// Read the units of `columns` of strip `key` not read yet while `budget` lasts, whole columns: the read under way
    /// first, then the units oldest first, each from its first step not read on along time, a read going on into the
    /// next units while the budget holds its blocks, the blocks of its first slice at least: a block is read once. A read whose
    /// blocks the budget doesn't hold reads a band of tiles at a time, at least one, and goes on at the next layouts;
    /// the blocks read.
    pub(super) fn read<P: PieceSources>(
        &mut self,
        chain: &ChainReader<P>,
        reading: &Reading<'_>,
        key: StripKey,
        columns: &Range<u64>,
        budget: &mut usize,
    ) -> Result<usize, HeatmapError> {
        let at = self.strips.iter().position(|s| s.key == key).unwrap_or_else(|| {
            self.strips.push(Strip { key, units: BTreeMap::new(), job: None, end: 0 });
            self.strips.len() - 1
        });
        let held = self.held(reading, &key);
        let Some(strip) = self.strips.get_mut(at) else { return Ok(0) };
        strip.end = held.end;
        let wanted = units(columns);
        for u in wanted.clone() {
            strip.units.entry(u).or_insert_with(|| {
                let unit = Unit::new(key.rows, key.steps(u).start);
                self.bytes += unit.bytes();
                unit
            });
        }
        let left = |units: &BTreeMap<u64, Unit>, u: u64| units.get(&u).map_or(0..0, |unit| unit.left(&key.steps(u), &held));
        let unit_of = |item: u64| (item >> key.shift) / UNIT_COLUMNS;
        let mut read = 0;
        while *budget > 0 {
            // the read under way goes on while it is wanted, its units kept and read up to it
            let on = strip.job.take().filter(|j| {
                let run = unit_of(j.steps.start)..unit_of(j.steps.end - 1) + 1;
                wanted.contains(&run.start)
                    && left(&strip.units, run.start).start == j.steps.start
                    && j.steps.end <= held.end
                    && run.clone().all(|u| strip.units.contains_key(&u))
            });
            let Some(job) = on.or_else(|| {
                let from = wanted.clone().map(|u| left(&strip.units, u)).find(|l| !l.is_empty())?;
                let to = reach(&strip.units, (reading, &key), (&held, &wanted), &from, *budget);
                Some(Job::new(&key, from.start..to, reading.index))
            }) else {
                break;
            };
            let blocks;
            (blocks, strip.job) = advance(chain, (reading, &key), job, &mut strip.units, budget)?;
            read += blocks;
        }
        Ok(read)
    }

    /// The strip drawn last beside `key`, with rows on the same scale: what stands in for steps on another PC.
    pub(super) fn drawn_last(&self, key: &StripKey) -> Option<StripKey> {
        let used = |s: &Strip| s.units.values().map(|u| u.used).max().filter(|u| *u > 0);
        let like = self.strips.iter().filter(|s| s.key != *key && s.key.rows == key.rows && s.key.scale == key.scale);
        like.filter_map(|s| Some((used(s)?, s.key))).max_by_key(|(used, _)| *used).map(|(_, k)| k)
    }

    /// Draw the units of `columns` of strip `key` onto `canvas`, keeping the highest level of each point; a preview
    /// only above the rows the main strip covers, the main strip marking them. The blocks that met them and didn't read.
    pub(super) fn draw<F: Fn(i64, i64) -> Range<usize>>(
        &mut self,
        (key, columns): (&StripKey, &Range<u64>),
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
                let covers = if unit.covers(key, first + c as u64) { rows } else { 0 };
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

/// Where a read of strip `key` from the start of `left`, a unit's steps yet to read, ends: past a slice while the
/// grid holds more and `budget`, or the first slice's blocks past it, holds the blocks of the steps so far, on into
/// the next units of `wanted` read nothing of yet, then on over the columns the blocks so far hold. A block holds
/// many steps: a read ends where its blocks do, and the next read doesn't visit them again.
fn reach(
    units: &BTreeMap<u64, Unit>,
    (reading, key): (&Reading<'_>, &StripKey),
    (held, wanted): (&Range<u64>, &Range<u64>),
    left: &Range<u64>,
    budget: usize,
) -> u64 {
    let slice = SLICE_COLUMNS << key.shift;
    // the end of the slice from step `at`, None where a read can't go on
    let slice_end = |at: u64| {
        let u = (at >> key.shift) / UNIT_COLUMNS;
        let steps = key.steps(u);
        let next = at != steps.start || (wanted.contains(&u) && units.get(&u).is_some_and(|unit| unit.left(&steps, held).start == at));
        (at < held.end && next).then(|| ((at / slice + 1) * slice).min(held.end))
    };
    let cost = |to: u64| reading.blocks(key, &(left.start..to), 0..BANDS);
    let mut to = ((left.start / slice + 1) * slice).min(left.end);
    let budget = budget.max(cost(to));
    while let Some(more) = slice_end(to) {
        if cost(more) <= budget {
            to = more;
            continue;
        }
        // the steps of the next slice the blocks so far hold, found by halving: a block may end within a column
        let paid = cost(to);
        let (mut lo, mut hi) = (to, more);
        while hi - lo > 1 {
            let mid = u64::midpoint(lo, hi);
            if cost(mid) <= paid {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return lo;
    }
    to
}

/// Read on `job` of strip `key` while `budget` lasts, the most bands whose blocks it holds at a time, one at least:
/// the blocks read, and the job when bands are left. Its columns are drawn once every band is read.
fn advance<P: PieceSources>(
    chain: &ChainReader<P>,
    (reading, key): (&Reading<'_>, &StripKey),
    mut job: Job,
    units: &mut BTreeMap<u64, Unit>,
    budget: &mut usize,
) -> Result<(usize, Option<Job>), HeatmapError> {
    let mut read = 0;
    while job.bands < BANDS && *budget > 0 {
        let from = job.bands;
        let to = (from + 2..=BANDS)
            .rev()
            .find(|to| reading.blocks(key, &job.steps, from..*to) <= *budget)
            .unwrap_or(from + 1);
        let blocks = read_steps(chain, (reading, key), (&mut job, from..to), units)?;
        read += blocks;
        // a read of no blocks costs one: a window past the grid's end still ends
        *budget = budget.saturating_sub(blocks.max(1));
        job.bands = to;
    }
    if job.bands < BANDS {
        return Ok((read, Some(job)));
    }
    let index = reading.index;
    let first = key.columns(&job.steps).start;
    for (c, t) in (first..).zip(&job.ticks) {
        let Some(unit) = units.get_mut(&(c / UNIT_COLUMNS)) else { continue };
        if let Some(at) = unit.ticks.get_mut(usize::try_from(c % UNIT_COLUMNS).unwrap_or(usize::MAX)) {
            *at = (at.0.min(t.0), at.1.max(t.1));
        }
    }
    let unit_of = |item: u64| (item >> key.shift) / UNIT_COLUMNS;
    for (u, unit) in units.range_mut(unit_of(job.steps.start)..=unit_of(job.steps.end - 1)) {
        let end = key.steps(*u).end.min(job.steps.end);
        if unit.next <= unit.whole {
            unit.whole = unit.whole.max(end.min(job.reached));
        }
        unit.next = unit.next.max(end);
        unit.reached = (index.whole_end(key.blocks) >> key.shift) << key.shift;
        unit.held = index.items().end;
    }
    Ok((read, None))
}

/// Read bands `bands` of the time steps of `job` of strip `key` into the units they lie in, the ticks of their columns
/// into the job; the blocks read.
fn read_steps<P: PieceSources>(
    chain: &ChainReader<P>,
    (reading, key): (&Reading<'_>, &StripKey),
    (job, bands): (&mut Job, Range<usize>),
    units: &mut BTreeMap<u64, Unit>,
) -> Result<usize, HeatmapError> {
    let index = reading.index;
    let shift = key.shift;
    let steps = job.steps.clone();
    let unit_of = |item: u64| (item >> shift) / UNIT_COLUMNS;
    let run = unit_of(steps.start)..unit_of(steps.end.saturating_sub(1)) + 1;
    let mut open: Vec<&mut Unit> = units.range_mut(run.clone()).map(|(_, u)| u).collect();
    let cells = reading.band(bands);
    let Some(ticks) = reading.ticks(&steps).filter(|_| !cells.is_empty()) else {
        return Ok(0);
    };
    let first = key.columns(&steps).start;
    let spans = &mut job.ticks;
    let rows = key.rows;
    let half = reading.half;
    let level_of = |v: f64| lane_level(key.scale, v * reading.value_scale);
    // the unit of the run, the column in it and in the job of time step `item`, of those read
    let place = |item: u64| {
        if !steps.contains(&item) {
            return None;
        }
        let column = item >> shift;
        let v = (column / UNIT_COLUMNS).checked_sub(run.start)?;
        let read = usize::try_from(column - first).ok()?;
        Some((usize::try_from(v).ok()?, usize::try_from(column % UNIT_COLUMNS).ok()?, read))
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
                    let Some((v, column, read)) = place(item) else { continue };
                    let Some(unit) = open.get_mut(v) else { continue };
                    if let Some(t) = spans.get_mut(read)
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
            let Some((v, column, read)) = place(n.first_item) else { return };
            let Some(unit) = open.get_mut(v) else { return };
            let last = n.first_item + n.items.saturating_sub(1);
            if let (Some(a), Some(b), Some(t)) = (index.tick_of(n.first_item), index.tick_of(last), spans.get_mut(read)) {
                *t = (t.0.min(a.saturating_sub(half)), t.1.max(b.saturating_add(half)));
            }
            let Some(c) = n.stats.channels.first() else { return };
            let r = reading.rows_of(&n.cells.first().cloned().unwrap_or(0..0), 1.0, rows);
            if let Some(levels) = unit.levels.get_mut(column * rows..(column + 1) * rows) {
                put(levels, r, level_of(c.max[0].as_f64()));
            }
        })?,
    };
    // the read's blocks that didn't read, counted once: by its first unit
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
fn read_cells_of<T: GridValue + Default, P: PieceSources>(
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
