//! Limits of a table's columns, masks over two of them, and which rows lie outside (DATA-6).
//!
//! ```
//! # fn main() -> Result<(), eventfull_dataset_view::ViewError> {
//! use eventfull_dataset::MemoryTable;
//! use eventfull_dataset_view::{ColumnLimit, Limits};
//!
//! let table = MemoryTable::load_sweep(25.0);
//! let limits = Limits { columns: vec![ColumnLimit::new("efficiency", Some(95.0), None)?], masks: Vec::new() };
//! let outside = limits.outside(&table)?;
//! assert_eq!(outside.to_string(), "2 of 24 outside");
//! assert!(!outside.pass());
//! # Ok(())
//! # }
//! ```

use std::fmt;
use std::ops::ControlFlow;

use eventfull_dataset::{Columns, RowCount, RowSet, TableSource, scan};

use crate::ViewError;

/// The least and the greatest a column may be, in its unit. A value at a limit is inside.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnLimit {
    /// The column's name.
    column: String,
    lower: Option<f64>,
    upper: Option<f64>,
}

impl ColumnLimit {
    /// The column named `column` from `lower` to `upper`, None for no limit on that side.
    ///
    /// An error for no limit at all, one that is no finite number, and a lower one above the upper one.
    pub fn new(column: &str, lower: Option<f64>, upper: Option<f64>) -> Result<Self, ViewError> {
        if lower.or(upper).is_none() {
            return Err(ViewError::Value("a limit has a lower or an upper end"));
        }
        if [lower, upper].into_iter().flatten().any(|v| !v.is_finite()) {
            return Err(ViewError::Value("a limit is a finite number"));
        }
        if lower.zip(upper).is_some_and(|(lower, upper)| lower > upper) {
            return Err(ViewError::Value("the lower limit lies above the upper one"));
        }
        Ok(Self { column: column.to_owned(), lower, upper })
    }

    /// The column's name.
    pub fn column(&self) -> &str {
        &self.column
    }

    /// The lower limit.
    pub fn lower(&self) -> Option<f64> {
        self.lower
    }

    /// The upper limit.
    pub fn upper(&self) -> Option<f64> {
        self.upper
    }

    /// Whether `v` is inside, a limit included.
    fn holds(&self, v: f64) -> bool {
        self.lower.is_none_or(|lower| lower <= v) && self.upper.is_none_or(|upper| v <= upper)
    }
}

/// Lines a curve has to stay between: the gain of a filter against frequency. A value on a line is inside.
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    /// The column the lines go along.
    across: String,
    /// The column they limit.
    column: String,
    lower: Vec<(f64, f64)>,
    upper: Vec<(f64, f64)>,
}

impl Mask {
    /// The column named `column` above the line `lower` and below the line `upper`, each the points it goes through as
    /// a value of the column `across` and one of `column`, in the columns' units. No points are no line, and beyond its
    /// first and its last point a line limits nothing.
    ///
    /// An error for no line at all, a line of one point, points that are not finite, and points whose first values do
    /// not rise; two of the same make a step.
    pub fn new(across: &str, column: &str, lower: Vec<(f64, f64)>, upper: Vec<(f64, f64)>) -> Result<Self, ViewError> {
        if lower.is_empty() && upper.is_empty() {
            return Err(ViewError::Value("a mask has a lower or an upper line"));
        }
        for line in [&lower, &upper] {
            if line.len() == 1 {
                return Err(ViewError::Value("a line of a mask has two points at least"));
            }
            if line.iter().any(|(x, y)| !(x.is_finite() && y.is_finite())) {
                return Err(ViewError::Value("a point of a mask is two finite numbers"));
            }
            if !line.is_sorted_by(|a, b| a.0 <= b.0) {
                return Err(ViewError::Value("the points of a mask rise"));
            }
        }
        Ok(Self {
            across: across.to_owned(),
            column: column.to_owned(),
            lower,
            upper,
        })
    }

    /// The names of the column it goes along and of the one it limits.
    pub fn columns(&self) -> (&str, &str) {
        (&self.across, &self.column)
    }

    /// The points of the lower line, none for no line.
    pub fn lower(&self) -> &[(f64, f64)] {
        &self.lower
    }

    /// The points of the upper line, none for no line.
    pub fn upper(&self) -> &[(f64, f64)] {
        &self.upper
    }

    /// Whether `y` at `x` is inside; None where no line is above or below `x`.
    fn holds(&self, x: f64, y: f64) -> Option<bool> {
        let (lower, upper) = (line_at(&self.lower, x), line_at(&self.upper, x));
        if lower.is_none() && upper.is_none() {
            return None;
        }
        // at a step the wider of the two sides holds
        Some(lower.is_none_or(|(least, _)| least <= y) && upper.is_none_or(|(_, most)| y <= most))
    }
}

/// The least and the greatest value of the line through `points` at `x`: two at a step, one else, None beyond its ends.
fn line_at(points: &[(f64, f64)], x: f64) -> Option<(f64, f64)> {
    let (from, to) = (points.partition_point(|p| p.0 < x), points.partition_point(|p| p.0 <= x));
    let at = points.get(from..to).unwrap_or_default().iter().map(|p| p.1);
    if let Some(least) = at.clone().reduce(f64::min) {
        return Some((least, at.reduce(f64::max).unwrap_or(least)));
    }
    let (last, next) = (points.get(from.checked_sub(1)?)?, points.get(from)?);
    let y = last.1 + (next.1 - last.1) * ((x - last.0) / (next.0 - last.0));
    Some((y, y))
}

/// The limits of a table: part of what describes it, so plain values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    /// Limits of single columns.
    pub columns: Vec<ColumnLimit>,
    /// Masks over two columns.
    pub masks: Vec<Mask>,
}

/// What one limit or mask found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    /// The rows it held a value of.
    pub checked: RowCount,
    /// Those outside.
    pub outside: RowCount,
}

/// The rows of a table that lie outside its limits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outside {
    /// The rows of the table.
    pub rows: RowCount,
    /// The rows with a value outside any limit.
    pub outside: RowSet,
    /// The rows no limit could be held to, as every value they ask of is missing: neither inside nor outside.
    pub unchecked: RowCount,
    /// What each limit of [Limits::columns] found, then each mask, in their order.
    pub found: Vec<Found>,
}

impl Outside {
    /// Whether every row was checked and none is outside: a missing value does not pass.
    pub fn pass(&self) -> bool {
        self.outside.is_empty() && self.unchecked.get() == 0
    }
}

/// For a list or a head: `2 of 24 outside`, `24 of 24 inside`, `2 of 24 outside, 1 not measured`.
impl fmt::Display for Outside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (rows, outside, unchecked) = (self.rows.get(), self.outside.count().get(), self.unchecked.get());
        if outside > 0 {
            write!(f, "{outside} of {rows} outside")?;
        } else {
            write!(f, "{} of {rows} inside", rows - unchecked)?;
        }
        if unchecked > 0 {
            write!(f, ", {unchecked} not measured")
        } else {
            Ok(())
        }
    }
}

impl Limits {
    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.masks.is_empty()
    }

    /// Whether they can hold for a table of `columns`: each column they name is there and holds numbers.
    pub fn check(&self, columns: &Columns) -> Result<(), ViewError> {
        let names = self.columns.iter().map(|limit| limit.column.as_str());
        for name in names.chain(self.masks.iter().flat_map(|mask| [mask.across.as_str(), mask.column.as_str()])) {
            columns.find_number(name)?;
        }
        Ok(())
    }

    /// The rows of `table` that lie outside. It reads the columns they name whole and may wait for a disk.
    ///
    /// A missing value is neither inside nor outside, an infinite one is held to a limit as any other. Without a limit
    /// every row is unchecked. An error where [Self::check] has one, and where the table can't be read.
    pub fn outside(&self, table: &dyn TableSource) -> Result<Outside, ViewError> {
        let columns = table.columns();
        let limits = self.columns.iter().map(|limit| Ok((columns.find_number(&limit.column)?, limit)));
        let limits = limits.collect::<Result<Vec<_>, ViewError>>()?;
        let masks = self.masks.iter().map(|m| Ok((columns.find_number(&m.across)?, columns.find_number(&m.column)?, m)));
        let masks = masks.collect::<Result<Vec<_>, ViewError>>()?;
        let mut asked: Vec<_> = limits.iter().map(|(at, _)| *at).collect();
        asked.extend(masks.iter().flat_map(|(across, at, _)| [*across, *at]));
        asked.sort_unstable();
        asked.dedup();
        let rows = table.all_rows();
        let mut all = Outside {
            found: vec![Found::default(); limits.len() + masks.len()],
            ..Outside::default()
        };
        let one = RowCount::new(1);
        scan(table, &asked, rows, |page| {
            for (at, row) in page.rows().iter().enumerate() {
                let number = |column| page.cell(column, at)?.number();
                let by_limits = limits.iter().map(|(column, limit)| Some(limit.holds(number(*column)?)));
                let by_masks = masks.iter().map(|(across, column, mask)| mask.holds(number(*across)?, number(*column)?));
                let (mut checked, mut out) = (false, false);
                for (found, holds) in all.found.iter_mut().zip(by_limits.chain(by_masks)) {
                    let Some(holds) = holds else { continue };
                    checked = true;
                    found.checked += one;
                    if !holds {
                        out = true;
                        found.outside += one;
                    }
                }
                all.rows += one;
                if out {
                    all.outside.extend([*row]);
                }
                if !checked {
                    all.unchecked += one;
                }
            }
            ControlFlow::Continue(())
        })?;
        Ok(all)
    }
}
