//! A plot laid out in points.

use std::ops::ControlFlow;

use eventfull_dataset::{ColumnFacts, RowCount, RowIndex, RowSet, Unit, scan};
use eventfull_view::histogram::{Axis as ValueAxis, Lies};

use super::data::{CurveData, TableData, factor};
use super::{Across, AxisLook, PlotData, PlotSpec, Side, Table};
use crate::place::{Ticks, ticks_of};
use crate::{Area, Place, Scale, Size, Tick, ValueRange, ViewError};

/// Room beside the values of an axis that fits them, as a share of their span.
const ROOM: f64 = 0.05;
/// The most labels an axis of rows shows.
const LABELS_MAX: usize = 24;

/// One axis of a laid-out plot.
#[derive(Debug, Clone, PartialEq)]
pub struct PlotAxis {
    /// Its name with the unit: `load current (A)`; the names of its curves where several stand on it. Empty for rows.
    pub title: String,
    /// The unit of its values.
    pub unit: Unit,
    /// Its scale and range, and where a value is along it.
    pub values: ValueAxis,
    /// Its ticks.
    pub ticks: Vec<Tick>,
    /// Where the fine lines between its ticks are, as [Tick::at] is; none on an axis of rows.
    pub fine: Vec<f64>,
    /// The values, of all rows, that a log axis has no place for: at or below 0.
    pub not_positive: RowCount,
    /// The values, of all rows, that are missing or infinite.
    pub missing: RowCount,
}

impl PlotAxis {
    /// What it does not show, for a line beside the plot: `3 values at or below 0 have no place on a log axis`. None
    /// where it shows all.
    pub fn left_out(&self) -> Option<String> {
        let left_out = self.values.scale == Scale::Log && self.not_positive.get() > 0;
        left_out.then(|| format!("{} values at or below 0 have no place on a log axis", self.not_positive.get()))
    }
}

/// One row of a curve, placed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotPoint {
    /// The row of the table.
    pub row: RowIndex,
    /// Where it is; outside the drawing for a value outside the axes.
    pub at: Place,
    /// The ends of its error bar from the top down, both at its x; None without one.
    pub error: Option<(f64, f64)>,
}

/// One column of one table, placed.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// Which of the tables given, 0 the plot's own.
    pub table: usize,
    /// Which of [PlotSpec::curves].
    pub curve: usize,
    /// The table's name, for a legend.
    pub name: String,
    /// The axis it stands on.
    pub side: Side,
    /// Its points in the order of the rows, in stretches: a line breaks where a cell is missing or has no place.
    pub strokes: Vec<Vec<PlotPoint>>,
}

/// The row nearest to a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Near {
    /// Which of the tables, 0 the plot's own.
    pub table: usize,
    /// Which of [PlotSpec::curves].
    pub curve: usize,
    /// The point, with its row.
    pub point: PlotPoint,
}

/// A plot laid out: its axes with ticks, and its curves in points.
#[derive(Debug, Clone, PartialEq)]
pub struct Plot {
    /// The room it was laid out in.
    pub size: Size,
    /// The axis across.
    pub bottom: PlotAxis,
    /// The axis at the left.
    pub left: PlotAxis,
    /// The axis at the right, where a curve stands on it.
    pub right: Option<PlotAxis>,
    /// The curves, the plot's own table first; a painter draws them from the last to the first.
    pub curves: Vec<Curve>,
}

impl Plot {
    /// Places `data`, read for `spec`, in a plot of `size`. An axis without a range of its own fits every value of its
    /// columns, also those the read left out.
    ///
    /// Laid out again with another range, scale or size, `data` stays good; other columns or tables need another read.
    /// A range of the axis across that is a part of what was read shows no more rows than were read for the whole:
    /// [PlotData::zoomed] reads the rows there.
    ///
    /// An error for no room, and for a `spec` whose curves are not those of `data`.
    pub fn layout(data: &PlotData, spec: &PlotSpec, size: Size) -> Result<Self, ViewError> {
        if data.tables.iter().any(|t| t.curves.len() != spec.curves.len()) {
            return Err(ViewError::Value("the plot was read for other curves"));
        }
        let bottom = match spec.across {
            Across::Rows => rows_axis(data, spec.bottom.range, size.width)?,
            Across::Column(_) => {
                let facts: Vec<_> = data.tables.iter().map(|t| t.across_facts).collect();
                let title = titled(&data.across.0, &data.across.1);
                axis(title, &data.across.1, spec.bottom, &facts, size.width, Lies::Across)?
            }
        };
        let left = side_axis(data, spec, Side::Left, size)?;
        let stands_right = spec.curves.iter().any(|c| c.side == Side::Right);
        let right = if stands_right {
            Some(side_axis(data, spec, Side::Right, size)?)
        } else {
            None
        };
        let mut plot = Self { size, bottom, left, right, curves: Vec::new() };
        for (at, table) in data.tables.iter().enumerate() {
            for ((curve, numbers), spec) in table.curves.iter().enumerate().zip(&spec.curves) {
                let strokes = plot.strokes(table, numbers, spec.side);
                plot.curves.push(Curve {
                    table: at,
                    curve,
                    name: table.name.clone(),
                    side: spec.side,
                    strokes,
                });
            }
        }
        Ok(plot)
    }

    /// The point drawn nearest to `place`, at most `reach` points away. Of a long table it is one of the rows that were
    /// read, each a row of the table.
    pub fn row_at(&self, place: Place, reach: f64) -> Option<Near> {
        let mut near: Option<(f64, Near)> = None;
        for curve in &self.curves {
            for point in curve.strokes.iter().flatten() {
                let away = (point.at.x - place.x).hypot(point.at.y - place.y);
                if away <= reach && near.is_none_or(|(least, _)| away < least) {
                    near = Some((away, Near { table: curve.table, curve: curve.curve, point: *point }));
                }
            }
        }
        near.map(|(_, near)| near)
    }

    /// The rows of each of `tables` with a point of a curve in `area`, its edges included: also the rows that were not
    /// drawn, so it reads the tables and may wait for a disk. `tables` and `spec` are those the plot was read for.
    pub fn rows_in(&self, tables: &[Table<'_>], spec: &PlotSpec, area: Area) -> Result<Vec<RowSet>, ViewError> {
        let picked = tables.iter().map(|table| self.rows_of(table, spec, area));
        picked.collect()
    }

    fn rows_of(&self, table: &Table<'_>, spec: &PlotSpec, area: Area) -> Result<RowSet, ViewError> {
        let columns = table.source.columns();
        let across = match &spec.across {
            Across::Rows => None,
            Across::Column(name) => {
                let at = columns.find_number(name)?;
                Some((at, factor(columns, at, &self.bottom.unit)?))
            }
        };
        let mut curves = Vec::with_capacity(spec.curves.len());
        for curve in &spec.curves {
            let at = columns.find_number(&curve.column)?;
            let axis = self.axis(curve.side).ok_or(ViewError::Value("the plot was laid out for other curves"))?;
            curves.push((at, factor(columns, at, &axis.unit)?, axis));
        }
        let mut asked: Vec<_> = across.iter().map(|(at, _)| *at).chain(curves.iter().map(|(at, ..)| *at)).collect();
        asked.sort_unstable();
        asked.dedup();
        let within = |v: f64, a: f64, b: f64| a.min(b) <= v && v <= a.max(b);
        let mut picked = RowSet::new();
        scan(table.source, &asked, table.source.all_rows(), |page| {
            for (place, row) in page.rows().iter().enumerate() {
                let value = |at, by: f64| Some(page.cell(at, place)?.number()? * by);
                let x = across
                    .map_or(Some(row.get() as f64), |(at, by)| value(at, by))
                    .and_then(|v| self.bottom.values.px(v));
                let inside = x.is_some_and(|x| within(x, area.from.x, area.to.x))
                    && curves.iter().any(|(at, by, axis)| {
                        let y = value(*at, *by).and_then(|v| axis.values.px(v)).map(|y| self.size.height - y);
                        y.is_some_and(|y| within(y, area.from.y, area.to.y))
                    });
                if inside {
                    picked.extend([*row]);
                }
            }
            ControlFlow::Continue(())
        })?;
        Ok(picked)
    }

    /// The axis at `side`.
    pub fn axis(&self, side: Side) -> Option<&PlotAxis> {
        match side {
            Side::Left => Some(&self.left),
            Side::Right => self.right.as_ref(),
        }
    }

    /// The points of one curve, broken where a cell has no place.
    fn strokes(&self, table: &TableData, curve: &CurveData, side: Side) -> Vec<Vec<PlotPoint>> {
        let mut strokes = vec![Vec::new()];
        let Some(axis) = self.axis(side) else {
            return Vec::new();
        };
        let down = |v: f64| axis.values.px(v).filter(|y| y.is_finite()).map(|y| self.size.height - y);
        for (at, (row, (x, y))) in table.rows.iter().zip(table.across.iter().zip(&curve.numbers)).enumerate() {
            if table.starts.binary_search(&at).is_ok() && strokes.last().is_some_and(|s| !s.is_empty()) {
                strokes.push(Vec::new());
            }
            let place = self.bottom.values.px(*x).filter(|x| x.is_finite()).zip(down(*y));
            let Some((left, top)) = place else {
                if strokes.last().is_some_and(|s| !s.is_empty()) {
                    strokes.push(Vec::new());
                }
                continue;
            };
            let off = curve.errors.get(at).copied().filter(|off| off.is_finite());
            // a bar whose foot has no place on a log axis ends at the axis
            let error = off.and_then(|off| Some((down(y + off.abs())?, down(y - off.abs()).unwrap_or(self.size.height))));
            if let Some(stroke) = strokes.last_mut() {
                stroke.push(PlotPoint { row: *row, at: Place { x: left, y: top }, error });
            }
        }
        strokes.retain(|s| !s.is_empty());
        strokes
    }
}

/// `name` with its unit.
fn titled(name: &str, unit: &Unit) -> String {
    if unit.is_none() {
        name.to_owned()
    } else {
        format!("{name} ({unit})")
    }
}

/// The axis at `side` over the curves there; over 0 to 1 where none stands on it.
fn side_axis(data: &PlotData, spec: &PlotSpec, side: Side, size: Size) -> Result<PlotAxis, ViewError> {
    let here = |at: &usize| spec.curves.get(*at).is_some_and(|c| c.side == side);
    let facts = data
        .tables
        .iter()
        .flat_map(|t| t.curves.iter().enumerate().filter(|(at, _)| here(at)).map(|(_, c)| c.facts));
    let names: Vec<_> = spec.curves.iter().filter(|c| c.side == side).map(|c| c.column.as_str()).collect();
    let look = if side == Side::Left { spec.left } else { spec.right };
    let unit = data.unit(side);
    axis(titled(&names.join(", "), unit), unit, look, &facts.collect::<Vec<_>>(), size.height, Lies::Up)
}

/// An axis over the values `facts` tell of, or over the range `look` sets.
fn axis(title: String, unit: &Unit, look: AxisLook, facts: &[ColumnFacts], len_px: f64, lies: Lies) -> Result<PlotAxis, ViewError> {
    let range = look.range.unwrap_or_else(|| fitted(look.scale, facts));
    let values = ValueAxis::new(look.scale, range, len_px).ok_or(ViewError::NoRoom)?;
    let Ticks { main, fine } = ticks_of(&values, unit, lies);
    let sum = |of: fn(&ColumnFacts) -> u64| RowCount::new(facts.iter().map(of).sum());
    Ok(PlotAxis {
        title,
        unit: unit.clone(),
        ticks: main,
        fine,
        values,
        not_positive: sum(|f| f.not_positive.get()),
        missing: sum(|f| f.missing.get() + f.infinite.get()),
    })
}

/// The range that shows every value, with some room beside them; 0 to 1 where there is none, 1 to 10 on a log axis.
fn fitted(scale: Scale, facts: &[ColumnFacts]) -> ValueRange {
    let least = facts
        .iter()
        .filter_map(|f| if scale == Scale::Log { f.least_positive } else { f.least })
        .reduce(f64::min);
    let most = facts.iter().filter_map(|f| f.most).reduce(f64::max);
    match (scale, least, most) {
        (Scale::Linear, Some(lo), Some(hi)) if lo < hi => {
            let room = (hi - lo) * ROOM;
            ValueRange { lo: lo - room, hi: hi + room }
        }
        (Scale::Linear, Some(v), Some(_)) => {
            let room = if v == 0.0 { 1.0 } else { v.abs() * ROOM };
            ValueRange { lo: v - room, hi: v + room }
        }
        (Scale::Linear, ..) => ValueRange { lo: 0.0, hi: 1.0 },
        (Scale::Log, Some(lo), Some(hi)) if lo < hi => {
            let room = (hi / lo).powf(ROOM);
            ValueRange { lo: lo / room, hi: hi * room }
        }
        (Scale::Log, Some(v), Some(hi)) if hi > 0.0 => ValueRange { lo: v / 2.0, hi: v * 2.0 },
        (Scale::Log, ..) => ValueRange { lo: 1.0, hi: 10.0 },
    }
}

/// The axis of rows, one place each, the ticks their labels or their numbers from 1. All rows where no `range` is set.
fn rows_axis(data: &PlotData, range: Option<ValueRange>, width: f64) -> Result<PlotAxis, ViewError> {
    let count = data.tables.iter().map(|t| t.count.get()).max().unwrap_or(0).max(1);
    let range = range.unwrap_or(ValueRange { lo: -0.5, hi: count as f64 - 0.5 });
    let values = ValueAxis::new(Scale::Linear, range, width).ok_or(ViewError::NoRoom)?;
    let ticks = data.tables.first().map_or_else(Vec::new, |table| {
        let inside = |row: &RowIndex| range.contains(row.get() as f64);
        let every = table.rows.iter().filter(|row| inside(row)).count().div_ceil(LABELS_MAX).max(1);
        let text = |at: usize, row: &RowIndex| match table.labels.get(at) {
            Some(label) => label.clone().unwrap_or_default(),
            None => (row.get() + 1).to_string(),
        };
        let rows = table.rows.iter().enumerate().filter(|(_, row)| inside(row)).step_by(every);
        rows.filter_map(|(at, row)| Some(Tick { at: values.px(row.get() as f64)?, text: text(at, row) }))
            .collect()
    });
    let none = RowCount::new(0);
    Ok(PlotAxis {
        title: String::new(),
        unit: Unit::none(),
        values,
        ticks,
        fine: Vec::new(),
        not_positive: none,
        missing: none,
    })
}
