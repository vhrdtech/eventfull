//! What a map needs of its grid, read a part at a time and put together.

use std::ops::Range;
use std::sync::Arc;

use eventfull_dataset::{CellCount, DatasetError, GridSource, Unit};
use eventfull_view::histogram::{Fraction, Lies};

use super::axis::AxisData;
use super::{ColourFit, Map, MapSpec, box_of, named, read_shown};
use crate::{Size, ValueRange, ViewError};

/// The most cells of a grid one map reads: 8 192 by 8 192.
const CELLS_READ_MAX: CellCount = CellCount::new(1 << 26);
/// The most cells whose quantiles are found, all of which are held for it: 128 MiB of numbers.
const CELLS_RANKED_MAX: CellCount = CellCount::new(1 << 24);
/// The cells read at a time.
const CELLS_EACH: u32 = 1 << 18;

/// What a map needs of its grid: the cells shown, those too narrow to tell apart put together.
#[derive(Debug, Clone, PartialEq)]
pub struct MapData {
    /// What it was read for
    spec: MapSpec,
    across: AxisData,
    up: AxisData,
    /// The least finite number of each cell, a row along the axis across after the other; NaN where all are missing
    least: Arc<[f64]>,
    greatest: Arc<[f64]>,
    title: String,
    unit: Unit,
    /// The ends of the colours, as the spec's fit finds them
    fitted: Option<ValueRange>,
    missing: CellCount,
    infinite: CellCount,
}

impl MapData {
    /// Reads the cells `spec` shows of `grid` for a picture of `size`. It may wait for a disk.
    ///
    /// Of an axis with a range, only the cells the range shows a part of are read. Where an axis has more cells than
    /// points there, neighbours that are no wider than a point together become one, which keeps the greatest and the
    /// least of its numbers; a cell wider than a point stands alone.
    ///
    /// An error for an axis the grid does not have or that is named twice, a place past an axis' end, a number the cells
    /// do not have, places at or below 0 on a log axis, a range or shares without two ends, no room, and more cells
    /// than a map takes: 67 108 864, or 16 777 216 where their quantiles are asked for ([ViewError::TooManyCells]).
    pub fn read(grid: &dyn GridSource, spec: &MapSpec, size: Size) -> Result<Self, ViewError> {
        let axes = grid.axes();
        let (across, up) = (grid.axis(&spec.across)?, grid.axis(&spec.up)?);
        if across == up {
            return Err(ViewError::Value("a map needs two axes of the grid"));
        }
        if let ColourFit::Quantiles { low, high } = spec.fit
            && low >= high
        {
            return Err(ViewError::Value("the lower share of the colours is below the higher one"));
        }
        check_ranges(spec)?;
        let axis = |at: usize, scale, range, len_px| {
            let axis = axes.get(at).ok_or(ViewError::Nothing)?;
            AxisData::read(axis, scale, range, len_px)
        };
        let columns = axis(across, spec.across_scale, spec.across_range, size.width)?;
        let rows = axis(up, spec.up_scale, spec.up_range, size.height)?;
        let mut taken = Taken::new(spec, (&columns, &rows))?;
        if let (Some(along), Some(upwards)) = (Lines::of(&columns, 1), Lines::of(&rows, columns.cells.len())) {
            // the cells come with the grid's later axis fastest
            let (slow, fast) = if across > up {
                ((up, &upwards), (across, &along))
            } else {
                ((across, &along), (up, &upwards))
            };
            taken.read(slow.1, fast.1, |slow_part, fast_part| {
                let cells = box_of(grid, &[(slow.0, slow_part), (fast.0, fast_part)], &spec.at)?;
                read_shown(grid, &cells, spec.shown)
            })?;
        }
        let (title, unit) = named(grid, spec.shown);
        Ok(Self {
            spec: spec.clone(),
            across: columns,
            up: rows,
            fitted: taken.fitted(spec.fit),
            least: taken.least.into(),
            greatest: taken.greatest.into(),
            title,
            unit,
            missing: CellCount::new(taken.missing),
            infinite: CellCount::new(taken.infinite),
        })
    }

    /// The map of `spec` in a picture of `size`.
    pub(super) fn place(&self, spec: &MapSpec, size: Size) -> Result<Map, ViewError> {
        let laid = MapSpec {
            across_range: spec.across_range,
            up_range: spec.up_range,
            block: spec.block,
            range: spec.range,
            ..self.spec.clone()
        };
        if laid != *spec {
            return Err(ViewError::Value("the map was read for other cells"));
        }
        if spec.range.is_none() && self.spec.range.is_some() && spec.fit != ColourFit::All {
            return Err(ViewError::Value("the map was read with colours that were set, so its quantiles are not known"));
        }
        check_ranges(spec)?;
        Ok(Map {
            size,
            across: self.across.place(spec.across_range, size.width, Lies::Across)?,
            up: self.up.place(spec.up_range, size.height, Lies::Up)?,
            least: self.least.clone(),
            greatest: self.greatest.clone(),
            block: spec.block,
            title: self.title.clone(),
            unit: self.unit.clone(),
            range: spec.range.or(self.fitted),
            missing: self.missing,
            infinite: self.infinite,
        })
    }
}

/// Refuses a range that an axis of the map can't have.
fn check_ranges(spec: &MapSpec) -> Result<(), ViewError> {
    for (scale, range) in [(spec.across_scale, spec.across_range), (spec.up_scale, spec.up_range)] {
        range.map_or(Ok(()), |range| crate::plot::check_range(scale, range))?;
    }
    Ok(())
}

/// The places of one axis that are read, and where each goes among the cells of the map.
struct Lines {
    places: Range<u32>,
    /// The map's cell of each place
    cells: Vec<u32>,
    /// How far two cells next to each other along this axis are apart in the map's list
    step: usize,
}

impl Lines {
    fn of(axis: &AxisData, step: usize) -> Option<Self> {
        Some(Self { places: axis.places()?, cells: axis.cell_of_place(), step })
    }

    /// What each of `places` adds to the place in the map's list.
    fn offsets(&self, places: &Range<u32>) -> Vec<usize> {
        let from = (places.start - self.places.start) as usize;
        let cells = self.cells.iter().skip(from).take((places.end - places.start) as usize);
        cells.map(|cell| *cell as usize * self.step).collect()
    }
}

/// The cells of a grid as they are taken in, put together to the cells of a map.
struct Taken {
    least: Vec<f64>,
    greatest: Vec<f64>,
    missing: u64,
    infinite: u64,
    /// Every finite number, where quantiles are asked for
    ranked: Option<Vec<f64>>,
}

impl Taken {
    fn new(spec: &MapSpec, (across, up): (&AxisData, &AxisData)) -> Result<Self, ViewError> {
        let places = |axis: &AxisData| u64::from(axis.places().map_or(0, |places| places.end - places.start));
        let asked = CellCount::new(places(across) * places(up));
        let ranks = spec.range.is_none() && spec.fit != ColourFit::All;
        for (max, to, applies) in [(CELLS_READ_MAX, "show", true), (CELLS_RANKED_MAX, "find their quantiles", ranks)] {
            if applies && asked > max {
                return Err(ViewError::TooManyCells { asked, max, to });
            }
        }
        let cells = across.cells.len() * up.cells.len();
        Ok(Self {
            least: vec![f64::NAN; cells],
            greatest: vec![f64::NAN; cells],
            missing: 0,
            infinite: 0,
            ranked: ranks.then(Vec::new),
        })
    }

    /// Reads the places of two axes a part at a time; the cells of a part come with those of `fast` fastest.
    fn read(
        &mut self,
        slow: &Lines,
        fast: &Lines,
        part: impl Fn(Range<u32>, Range<u32>) -> Result<Vec<f64>, ViewError>,
    ) -> Result<(), ViewError> {
        let fast_each = (fast.places.end - fast.places.start).clamp(1, CELLS_EACH);
        for slow_part in parts(&slow.places, CELLS_EACH / fast_each) {
            for fast_part in parts(&fast.places, fast_each) {
                let numbers = part(slow_part.clone(), fast_part.clone())?;
                let (slow, fast) = (slow.offsets(&slow_part), fast.offsets(&fast_part));
                let asked = slow.len() * fast.len();
                if numbers.len() != asked {
                    let how = format!("a read gave {} cells for {asked}", numbers.len());
                    return Err(DatasetError::Damaged(how).into());
                }
                for (slow, line) in slow.iter().zip(numbers.chunks(fast.len().max(1))) {
                    fast.iter().zip(line).for_each(|(fast, v)| self.take(slow + fast, *v));
                }
            }
        }
        Ok(())
    }

    /// Takes in one number of the map's cell `at`. A finite one goes before an infinite one, and that before none.
    fn take(&mut self, at: usize, v: f64) {
        let (Some(least), Some(greatest)) = (self.least.get_mut(at), self.greatest.get_mut(at)) else {
            return;
        };
        if v.is_nan() {
            self.missing += 1;
        } else if v.is_infinite() {
            self.infinite += 1;
            if least.is_nan() {
                (*least, *greatest) = (v, v);
            }
        } else {
            if let Some(ranked) = &mut self.ranked {
                ranked.push(v);
            }
            if least.is_finite() {
                (*least, *greatest) = (least.min(v), greatest.max(v));
            } else {
                (*least, *greatest) = (v, v);
            }
        }
    }

    /// The ends of the colours.
    fn fitted(&mut self, fit: ColourFit) -> Option<ValueRange> {
        if let (ColourFit::Quantiles { low, high }, Some(ranked)) = (fit, &mut self.ranked) {
            return ValueRange::new(quantile(ranked, low)?, quantile(ranked, high)?);
        }
        let finite = |of: &[f64], better: fn(f64, f64) -> f64| of.iter().copied().filter(|v| v.is_finite()).reduce(better);
        ValueRange::new(finite(&self.least, f64::min)?, finite(&self.greatest, f64::max)?)
    }
}

/// `places` in parts of `each`, the last what is left.
fn parts(places: &Range<u32>, each: u32) -> impl Iterator<Item = Range<u32>> + use<> {
    let end = places.end;
    places
        .clone()
        .step_by(each.max(1) as usize)
        .map(move |from| from..from.saturating_add(each).min(end))
}

/// The quantile `q` of `numbers`, as [ColourFit::Quantiles] says; they come out in another order. None without a number.
fn quantile(numbers: &mut [f64], q: Fraction) -> Option<f64> {
    let at = q.get() * numbers.len().checked_sub(1)? as f64;
    let below = at.floor() as usize;
    let (_, lower, above) = numbers.select_nth_unstable_by(below, f64::total_cmp);
    let lower = *lower;
    let upper = above.iter().copied().reduce(f64::min).unwrap_or(lower);
    Some(lower + (upper - lower) * (at - below as f64))
}
