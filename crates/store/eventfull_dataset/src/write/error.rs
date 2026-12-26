//! Why a table or a grid is not written.

use std::fmt;

use eventfull_core::PathFault;
use exact_units::Bytes;

use crate::{DatasetError, RowCount, RowIndex};

/// Why a table or a grid is not written, beside what a read can fail of too. Its text is for a person. A later version
/// adds cases.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteError {
    /// Another writer writes the table at this path now.
    Writing {
        /// The path.
        path: String,
    },
    /// Something is at this path, and the new one does not say that it replaces it.
    Taken {
        /// The path.
        path: String,
    },
    /// The path can't have a table or a grid.
    Path {
        /// The path.
        path: String,
        /// The rule of paths it breaks; none for a path of another root than `data/`.
        fault: Option<PathFault>,
    },
    /// The path was removed or given to something else while the table was written. Its rows are in its run.
    Gone {
        /// The path the table was at first.
        path: String,
    },
    /// A cell its column can't store as it is. Nothing of its block was written.
    Cell {
        /// The column's name.
        column: String,
        /// The row in the table.
        row: RowIndex,
        /// What is wrong: `it is no whole number`.
        why: &'static str,
    },
    /// A column of times on a clock that gives none.
    Clock {
        /// The column's name.
        column: String,
        /// What is wrong with the clock.
        why: &'static str,
    },
    /// A note, or the description of all columns, is longer than a project keeps.
    TooLong {
        /// What: `note`.
        what: &'static str,
        /// Its bytes.
        has: Bytes<u64>,
        /// The most it may have.
        max: Bytes<u64>,
    },
    /// A table without a column of numbers, with more rows one after the other that have no cell than a file may claim. Nothing of the
    /// block was written.
    NoCells {
        /// The rows without a cell.
        rows: RowCount,
        /// The most there may be.
        max: RowCount,
    },
    /// A grid without a quantity.
    NoQuantity,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Writing { path } => write!(f, "{path:?} is being written"),
            Self::Taken { path } => write!(f, "something is kept at {path:?} already"),
            Self::Path { path, fault: None } => write!(f, "{path:?} is not under data/"),
            Self::Path { path, fault: Some(fault) } => write!(f, "{path:?} is no path of a table: {fault:?}"),
            Self::Gone { path } => write!(f, "{path:?} was removed or replaced while it was written"),
            Self::Cell { column, row, why } => write!(f, "row {} of column {column:?}: {why}", row.get()),
            Self::Clock { column, why } => write!(f, "the clock of column {column:?}: {why}"),
            Self::TooLong { what, has, max } => write!(f, "the {what} has {} bytes, {} at most", has.get(), max.get()),
            Self::NoCells { rows, max } => write!(f, "{} rows one after the other have no cell, {} at most", rows.get(), max.get()),
            Self::NoQuantity => write!(f, "a grid has a quantity at least"),
        }
    }
}

impl std::error::Error for WriteError {}

impl From<WriteError> for DatasetError {
    fn from(e: WriteError) -> Self {
        Self::Write(e)
    }
}
