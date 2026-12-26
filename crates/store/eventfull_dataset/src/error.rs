//! Why a table or a grid is refused, or a read of it failed.

use std::fmt;
use std::sync::Arc;

use eventfull_store::StoreError;
use exact_units::Bytes;

use crate::{CellCount, ColumnIndex, RowCount, WriteError};

/// Why a table or a grid is refused, or a read of it failed. It is of that table alone: others read on.
///
/// Its text is for a person, without the table's name, which the caller has: `no column "loss"`. A later version adds
/// cases.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DatasetError {
    /// No column has this name.
    NoColumn(String),
    /// The table has no column at this place.
    NoColumnAt(ColumnIndex),
    /// Two columns, conditions or axes have this name.
    Twice(String),
    /// A name, a unit or a text that can't be one, and why.
    Text {
        /// The text, cut to the most a name holds.
        text: String,
        /// What is wrong with it: `it is empty`.
        why: &'static str,
    },
    /// A column is of another kind than what was asked of it, or put into it.
    Kind {
        /// The column's name.
        column: String,
        /// What it holds: `text`.
        holds: &'static str,
        /// What was asked for: `numbers`.
        asked: &'static str,
    },
    /// The columns of a table do not hold the same number of cells.
    Lengths {
        /// The column that differs from the first.
        column: String,
        /// Its cells.
        cells: RowCount,
        /// The cells of the first column.
        rows: RowCount,
    },
    /// One read asks for more cells than [CELLS_MAX](crate::CELLS_MAX). Read fewer rows at a time, or reduced ones.
    TooMany {
        /// The cells asked for.
        asked: CellCount,
        /// The most one read gives.
        max: CellCount,
    },
    /// One read asks for texts of more bytes than [READ_BYTES_MAX](crate::READ_BYTES_MAX). Read fewer rows at a time;
    /// [scan](crate::scan) does so by itself. For one row: read fewer columns.
    TooLong {
        /// The most one read gives.
        max: Bytes<u64>,
    },
    /// More columns or axes than a table or a grid may have.
    TooWide {
        /// How many it has.
        has: usize,
        /// How many it may have.
        max: usize,
    },
    /// An axis or a box that is none, and why: `its places do not rise`.
    Axis {
        /// The axis' name.
        axis: String,
        /// What is wrong.
        why: &'static str,
    },
    /// What is stored contradicts itself, and how: `the run it names is not in this project`.
    Damaged(String),
    /// The store refused, or failed to read or write.
    Store(StoreFailure),
    /// It is not written, and why.
    Write(WriteError),
}

/// An error of the store, shared. Two are equal when they are the same one: an I/O error has no other equality.
#[derive(Debug, Clone)]
pub struct StoreFailure(pub Arc<StoreError>);

impl PartialEq for StoreFailure {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for StoreFailure {}

impl From<StoreError> for DatasetError {
    fn from(e: StoreError) -> Self {
        Self::Store(StoreFailure(Arc::new(e)))
    }
}

impl fmt::Display for DatasetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoColumn(name) => write!(f, "no column {name:?}"),
            Self::NoColumnAt(at) => write!(f, "no column at place {}", at.get()),
            Self::Twice(name) => write!(f, "two are named {name:?}"),
            Self::Text { text, why } => write!(f, "{text:?} is no name: {why}"),
            Self::Kind { column, holds, asked } => write!(f, "column {column:?} holds {holds}, not {asked}"),
            Self::Lengths { column, cells, rows } => {
                write!(f, "column {column:?} has {} cells where the first has {}", cells.get(), rows.get())
            }
            Self::TooMany { asked, max } => write!(f, "{} cells asked for at once, {} at most", asked.get(), max.get()),
            Self::TooLong { max } => write!(f, "texts of more than {} bytes asked for at once", max.get()),
            Self::TooWide { has, max } => write!(f, "{has} columns or axes, {max} at most"),
            Self::Axis { axis, why } => write!(f, "axis {axis:?}: {why}"),
            Self::Damaged(how) => write!(f, "damaged: {how}"),
            Self::Store(e) => e.0.fmt(f),
            Self::Write(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for DatasetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(&*e.0),
            Self::Write(e) => Some(e),
            _ => None,
        }
    }
}
