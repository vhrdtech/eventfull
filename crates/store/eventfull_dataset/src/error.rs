//! Why a table or a grid is refused, or a read of it failed.

use std::fmt;

use crate::{CellCount, ColumnIndex, RowCount};

/// Why a table or a grid is refused, or a read of it failed. It is of that table alone: others read on.
///
/// Its text is for a person, without the table's name, which the caller has: `no column "loss"`. A later version adds
/// cases, the store's refusal first.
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
            Self::TooWide { has, max } => write!(f, "{has} columns or axes, {max} at most"),
            Self::Axis { axis, why } => write!(f, "axis {axis:?}: {why}"),
            Self::Damaged(how) => write!(f, "damaged: {how}"),
        }
    }
}

impl std::error::Error for DatasetError {}
