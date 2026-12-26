//! What a plot shows, as plain values.

use eventfull_dataset::{Column, Columns, Role, Unit};

use crate::{Scale, ValueRange, ViewError};

/// What lies across a plot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Across {
    /// The rows in their order, one place each, named by the first label column: results per board. It is no time.
    #[default]
    Rows,
    /// The numbers of the column of this name.
    Column(String),
}

/// The axis a curve stands on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Side {
    /// The axis at the left.
    #[default]
    Left,
    /// The axis at the right, for another unit.
    Right,
}

/// How the points of a curve are drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Drawn {
    /// A line through them, broken where a cell is missing: a sweep.
    #[default]
    Line,
    /// A dot each, for rows in no order.
    Points,
    /// A line with a dot at each row: a sweep of a few rows.
    LineAndPoints,
    /// A bar each, from 0 or the axis' low end: results per board.
    Bars,
}

/// One curve of a plot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurveSpec {
    /// The name of its column of numbers.
    pub column: String,
    /// The axis it stands on.
    pub side: Side,
    /// How its points are drawn.
    pub drawn: Drawn,
}

/// How an axis is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AxisLook {
    /// How values are placed along it.
    pub scale: Scale,
    /// The values at its ends, in the axis' unit; None fits what is drawn.
    pub range: Option<ValueRange>,
}

/// What a plot shows: the columns by name, their axes and what is laid under them. It is part of a saved layout and
/// of a command, so it holds nothing of a window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlotSpec {
    /// What lies across.
    pub across: Across,
    /// The curves, the first in front. The first on a side gives that axis its unit.
    pub curves: Vec<CurveSpec>,
    /// The axis across.
    pub bottom: AxisLook,
    /// The axis at the left.
    pub left: AxisLook,
    /// The axis at the right, drawn where a curve stands on it.
    pub right: AxisLook,
    /// The names of other tables drawn under this one with the same columns: a family, an older version. Whoever
    /// reads the plot finds them ([PlotData::read](super::PlotData::read)).
    pub overlay: Vec<String>,
}

impl PlotSpec {
    /// The first plot of a table nobody described: along the first column that was set, else along the rows; the
    /// first measured column at the left, and the first that does not go with its unit at the right. Lines along a
    /// column, bars along the rows, where the first measured column stands alone. A frequency lies on a log axis.
    ///
    /// An error where the table has no column of numbers to draw: a register dump, which shows as rows alone.
    pub fn first(columns: &Columns) -> Result<Self, ViewError> {
        let column = columns.independent().map(|at| columns.get(at)).transpose()?;
        let is_frequency = column.is_some_and(|column| column.unit.factor_to(&Unit::from("Hz")).is_some());
        let across = column.map_or(Across::Rows, |column| Across::Column(column.name.clone()));
        let mut measured = columns.iter().filter(|c| c.is_number() && c.role == Role::Measured);
        let left = measured.next().ok_or(ViewError::Nothing)?;
        let drawn = if across == Across::Rows { Drawn::Bars } else { Drawn::Line };
        let mut curves = vec![CurveSpec { column: left.name.clone(), side: Side::Left, drawn }];
        if let Some(right) = measured.find(|c| c.unit.factor_to(&left.unit).is_none()).filter(|_| drawn == Drawn::Line) {
            curves.push(CurveSpec { column: right.name.clone(), side: Side::Right, drawn });
        }
        let bottom = AxisLook {
            scale: if is_frequency { Scale::Log } else { Scale::Linear },
            range: None,
        };
        Ok(Self { across, curves, bottom, ..Self::default() })
    }

    /// Whether a table of `columns` can be drawn so: the columns are there and hold numbers, those on one axis go
    /// together, and a range of a log axis begins above 0.
    pub fn check(&self, columns: &Columns) -> Result<(), ViewError> {
        if self.curves.is_empty() {
            return Err(ViewError::Nothing);
        }
        if let Across::Column(name) = &self.across {
            columns.find_number(name)?;
        }
        for look in [&self.bottom, &self.left, &self.right] {
            look.range.map_or(Ok(()), |range| check_range(look.scale, range))?;
        }
        for curve in &self.curves {
            let column = columns.get(columns.find_number(&curve.column)?)?;
            goes_with(column, &self.unit_of(curve.side, columns)?)?;
        }
        Ok(())
    }

    /// Whether the column named `name` can be drawn on `side` beside the curves there, and why not: what a menu asks
    /// for each column, and what a drag asks before it drops. A side without a curve takes any column of numbers.
    pub fn takes(&self, columns: &Columns, name: &str, side: Side) -> Result<(), ViewError> {
        let column = columns.get(columns.find_number(name)?)?;
        if self.curves.iter().any(|c| c.side == side) {
            goes_with(column, &self.unit_of(side, columns)?)
        } else {
            Ok(())
        }
    }

    /// The unit of the axis at `side`: that of its first curve.
    pub(super) fn unit_of(&self, side: Side, columns: &Columns) -> Result<Unit, ViewError> {
        match self.curves.iter().find(|c| c.side == side) {
            Some(first) => Ok(columns.get(columns.find_number(&first.column)?)?.unit.clone()),
            None => Ok(Unit::none()),
        }
    }
}

/// Refuses a range that an axis of `scale` can't have.
pub(crate) fn check_range(scale: Scale, range: ValueRange) -> Result<(), ViewError> {
    if !(range.lo.is_finite() && range.hi.is_finite() && range.lo < range.hi) {
        return Err(ViewError::Value("the range of an axis has two ends"));
    }
    if scale == Scale::Log && range.lo <= 0.0 {
        return Err(ViewError::Value("the range of a log axis begins above 0"));
    }
    Ok(())
}

/// Refuses a column whose unit does not go with `unit`.
fn goes_with(column: &Column, unit: &Unit) -> Result<(), ViewError> {
    match column.unit.factor_to(unit) {
        Some(_) => Ok(()),
        None => Err(ViewError::Units {
            column: column.name.clone(),
            unit: column.unit.symbol().to_owned(),
            with: unit.symbol().to_owned(),
        }),
    }
}
