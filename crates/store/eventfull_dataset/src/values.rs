//! The cells of a column, and one cell.

use std::sync::Arc;

use eventfull_time::Tick;
use exact_units::origins::UnixNanos;

use crate::ColumnKind;

/// A moment of the calendar in UTC: nanoseconds since 1970, from the year 1677 to 2262.
pub type Date = UnixNanos<i64>;

/// One cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cell<'a> {
    /// Nothing was measured or written here.
    Missing,
    /// A number in the column's unit, never NaN.
    Number(f64),
    /// A moment of the calendar.
    Date(Date),
    /// A tick of the clock the column names.
    Time(Tick),
    /// A text, or a choice.
    Text(&'a str),
}

impl Cell<'_> {
    /// The number, if it is one.
    pub fn number(self) -> Option<f64> {
        match self {
            Self::Number(v) => Some(v),
            _ => None,
        }
    }

    /// What it holds, for a message: `numbers`, `nothing`.
    pub fn holds(self) -> &'static str {
        match self {
            Self::Missing => "nothing",
            Self::Number(_) => "numbers",
            Self::Date(_) => "dates",
            Self::Time(_) => "times",
            Self::Text(_) => "text",
        }
    }
}

/// Cells of one column, one after the other.
#[derive(Debug, Clone, PartialEq)]
pub enum Values {
    /// Numbers in the column's unit; NaN where the cell is missing.
    Numbers(Vec<f64>),
    /// Moments of the calendar.
    Dates(Vec<Option<Date>>),
    /// Ticks of the clock the column names.
    Times(Vec<Option<Tick>>),
    /// Texts and choices; cells of the same text may share it.
    Texts(Vec<Option<Arc<str>>>),
}

impl Values {
    /// No cells yet, of a column of `kind`.
    pub fn of(kind: &ColumnKind) -> Self {
        match kind {
            ColumnKind::Number { .. } => Self::Numbers(Vec::new()),
            ColumnKind::Date => Self::Dates(Vec::new()),
            ColumnKind::Time(_) => Self::Times(Vec::new()),
            ColumnKind::Text | ColumnKind::Choice(_) => Self::Texts(Vec::new()),
        }
    }

    /// Whether these can be cells of a column of `kind`. It does not look at a choice's texts.
    pub fn fit(&self, kind: &ColumnKind) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(&Self::of(kind))
    }

    /// How many cells there are.
    pub fn len(&self) -> usize {
        match self {
            Self::Numbers(v) => v.len(),
            Self::Dates(v) => v.len(),
            Self::Times(v) => v.len(),
            Self::Texts(v) => v.len(),
        }
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The cell at `at`, 0 the first here; None past the last.
    pub fn get(&self, at: usize) -> Option<Cell<'_>> {
        Some(match self {
            Self::Numbers(v) => match *v.get(at)? {
                v if v.is_nan() => Cell::Missing,
                v => Cell::Number(v),
            },
            Self::Dates(v) => v.get(at)?.map_or(Cell::Missing, Cell::Date),
            Self::Times(v) => v.get(at)?.map_or(Cell::Missing, Cell::Time),
            Self::Texts(v) => v.get(at)?.as_deref().map_or(Cell::Missing, Cell::Text),
        })
    }

    /// The cells as numbers, NaN where one is missing; None for a column of another kind.
    pub fn numbers(&self) -> Option<&[f64]> {
        match self {
            Self::Numbers(v) => Some(v),
            _ => None,
        }
    }

    /// Adds one cell. False, and nothing added, for a cell of another kind.
    #[must_use]
    pub fn push(&mut self, cell: Cell<'_>) -> bool {
        match (self, cell) {
            (Self::Numbers(v), Cell::Number(n)) => v.push(n),
            (Self::Numbers(v), Cell::Missing) => v.push(f64::NAN),
            (Self::Dates(v), Cell::Date(d)) => v.push(Some(d)),
            (Self::Dates(v), Cell::Missing) => v.push(None),
            (Self::Times(v), Cell::Time(t)) => v.push(Some(t)),
            (Self::Times(v), Cell::Missing) => v.push(None),
            (Self::Texts(v), Cell::Text(t)) => v.push(Some(Arc::from(t))),
            (Self::Texts(v), Cell::Missing) => v.push(None),
            _ => return false,
        }
        true
    }

    /// Adds the cells of `more` at `places`, 0 the first of `more`, in the order given; a place past its end adds
    /// nothing. False, and nothing added, for cells of another kind.
    #[must_use]
    pub fn extend_from(&mut self, more: &Self, places: impl Iterator<Item = usize>) -> bool {
        match (self, more) {
            (Self::Numbers(v), Self::Numbers(m)) => v.extend(places.filter_map(|at| m.get(at))),
            (Self::Dates(v), Self::Dates(m)) => v.extend(places.filter_map(|at| m.get(at))),
            (Self::Times(v), Self::Times(m)) => v.extend(places.filter_map(|at| m.get(at))),
            (Self::Texts(v), Self::Texts(m)) => v.extend(places.filter_map(|at| m.get(at).cloned())),
            _ => return false,
        }
        true
    }
}
