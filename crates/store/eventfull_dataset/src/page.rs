//! What one read of a table gives.

use std::ops::Range;

use exact_units::Bytes;

use crate::{Cell, CellCount, ColumnIndex, DatasetError, RowCount, RowIndex, Values};

/// The most bytes of texts one read of several rows gives: 64 MiB. A row by itself is read whatever it holds.
pub const READ_BYTES_MAX: Bytes<u64> = Bytes::new(64 << 20);

/// The most cells one read gives, 32 MiB of numbers. A larger ask is refused, never cut short: no caller takes a part
/// for the whole.
pub const CELLS_MAX: CellCount = CellCount::new(1 << 22);

/// Rows of some columns, as one read gave them: which rows, and the cells of each column asked for.
///
/// The rows rise but need not follow each other: a reduced read leaves out most. [Self::row] says which one a cell is of.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The rows, rising
    rows: Vec<RowIndex>,
    /// The columns in the order asked for, each with a cell per row
    columns: Vec<(ColumnIndex, Values)>,
}

impl Page {
    /// The page of `rows`, which rise, with a cell per row in each of `columns`. Refused where they don't: a source
    /// that gave them would be believed.
    pub fn new(rows: Vec<RowIndex>, columns: Vec<(ColumnIndex, Values)>) -> Result<Self, DatasetError> {
        if !rows.is_sorted_by(|a, b| a < b) {
            return Err(DatasetError::Damaged("the rows of a page do not rise".into()));
        }
        if columns.iter().any(|(_, values)| values.len() != rows.len()) {
            return Err(DatasetError::Damaged("a page's columns differ in length".into()));
        }
        Ok(Self { rows, columns })
    }

    /// The rows it holds, rising.
    pub fn rows(&self) -> &[RowIndex] {
        &self.rows
    }

    /// The row at the place `at` of this page, 0 its first.
    pub fn row(&self, at: usize) -> Option<RowIndex> {
        self.rows.get(at).copied()
    }

    /// How many rows it holds.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether it holds no row.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The columns it holds, in the order asked for.
    pub fn columns(&self) -> &[(ColumnIndex, Values)] {
        &self.columns
    }

    /// The cells of `column`; None where it was not asked for.
    pub fn column(&self, column: ColumnIndex) -> Option<&Values> {
        self.columns.iter().find(|(at, _)| *at == column).map(|(_, values)| values)
    }

    /// The numbers of `column`, NaN where one is missing; None where it was not asked for or holds no numbers.
    pub fn numbers(&self, column: ColumnIndex) -> Option<&[f64]> {
        self.column(column)?.numbers()
    }

    /// The cell of `column` in the row at the place `at` of this page.
    pub fn cell(&self, column: ColumnIndex, at: usize) -> Option<Cell<'_>> {
        self.column(column)?.get(at)
    }
}

/// The rows of `rows` that a table of `count` rows has.
pub(crate) fn held(rows: &Range<RowIndex>, count: RowCount) -> Range<u64> {
    let end = rows.end.get().min(count.get());
    rows.start.get().min(end)..end
}

/// Refuses a read of `rows` rows of `columns` columns past [CELLS_MAX].
pub(crate) fn check_cells(rows: u64, columns: usize) -> Result<(), DatasetError> {
    let asked = CellCount::new(rows.saturating_mul(columns as u64));
    if asked > CELLS_MAX {
        Err(DatasetError::TooMany { asked, max: CELLS_MAX })
    } else {
        Ok(())
    }
}
