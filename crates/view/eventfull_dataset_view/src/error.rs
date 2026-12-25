//! Why something can't be drawn or compared.

use std::fmt;

use eventfull_dataset::{CellCount, DatasetError};

/// Why something can't be drawn or compared. Its text is for a person: a menu shows it beside what it disables.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ViewError {
    /// The table or the grid refused: no such column, or a read failed.
    Dataset(DatasetError),
    /// The unit of a column does not go with the unit it would stand beside: `V` on an axis in `A`.
    Units {
        /// The column.
        column: String,
        /// Its unit, empty for none.
        unit: String,
        /// The unit it would have to go with, empty for none.
        with: String,
    },
    /// There is no room: a width or a height that is not above 0.
    NoRoom,
    /// A description names nothing to draw.
    Nothing,
    /// A value of a description can't be one, and why: `the range of a log axis begins above 0`.
    Value(&'static str),
    /// A map takes more cells than it can. A part of the grid can be shown.
    TooManyCells {
        /// The cells asked for.
        asked: CellCount,
        /// The most it takes.
        max: CellCount,
        /// What they are for: `find their quantiles`.
        to: &'static str,
    },
    /// The table has no column of numbers that was set, so there is nothing to compare along.
    NoIndependent,
}

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let named = |unit: &str| if unit.is_empty() { "no unit".to_owned() } else { unit.to_owned() };
        match self {
            Self::Dataset(e) => write!(f, "{e}"),
            Self::Units { column, unit, with } => {
                write!(f, "{column:?} is in {} and does not go with {}", named(unit), named(with))
            }
            Self::NoRoom => f.write_str("no room to draw in"),
            Self::Nothing => f.write_str("no column to draw"),
            Self::Value(why) => f.write_str(why),
            Self::TooManyCells { asked, max, to } => {
                write!(f, "{} cells to {to}, {} at most: show a part of the grid", asked.get(), max.get())
            }
            Self::NoIndependent => f.write_str("no column of numbers is marked as set, so there is nothing to compare along"),
        }
    }
}

impl std::error::Error for ViewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dataset(e) => Some(e),
            _ => None,
        }
    }
}

impl From<DatasetError> for ViewError {
    fn from(e: DatasetError) -> Self {
        Self::Dataset(e)
    }
}
