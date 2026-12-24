//! A table to export: its columns, its facts and its rows in pieces.

use core::fmt;

use eventfull_time::Tick;
use exact_units::Ratio64;

use crate::{Kind, SourceError, Value};

/// Most columns of a table.
pub const COLUMNS_MAX: usize = 1024;
/// Most facts of a table.
pub const FACTS_MAX: usize = 256;
/// Most rows of one piece.
pub const PIECE_ROWS_MAX: usize = 1024;

/// One column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Its name.
    pub name: String,
    /// The unit of its values as text, such as `Hz`; empty for none. A time column's is the format's to write.
    pub unit: String,
    /// What it holds, a sentence.
    pub description: String,
    /// What its values are.
    pub kind: Kind,
}

/// One fact of a table: where it is from or how it was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    /// Its name, such as `Window`.
    pub name: String,
    /// Its value.
    pub value: Value,
    /// The unit of the value; empty for none.
    pub unit: String,
}

/// The clock of a table's times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeBase {
    /// Ticks a second.
    pub rate: Ratio64,
    /// The tick relative times are counted from.
    pub start: Tick,
    /// The nanoseconds from the Unix epoch to tick 0; `None` for a clock without a date.
    pub wall_zero: Option<i64>,
}

/// What stands above a table's rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    title: String,
    columns: Vec<Column>,
    facts: Vec<Fact>,
    time: Option<TimeBase>,
    rows: Option<u64>,
}

impl Head {
    /// The head of a table named `title` with `columns`.
    ///
    /// # Errors
    ///
    /// [HeadError] for no column or more than [COLUMNS_MAX].
    pub fn new(title: impl Into<String>, columns: Vec<Column>) -> Result<Self, HeadError> {
        match columns.len() {
            0 => Err(HeadError::NoColumn),
            n if n > COLUMNS_MAX => Err(HeadError::Columns(n)),
            _ => Ok(Self {
                title: title.into(),
                columns,
                facts: Vec::new(),
                time: None,
                rows: None,
            }),
        }
    }

    /// The head with `facts`.
    ///
    /// # Errors
    ///
    /// [HeadError::Facts] for more than [FACTS_MAX].
    pub fn with_facts(mut self, facts: Vec<Fact>) -> Result<Self, HeadError> {
        if facts.len() > FACTS_MAX {
            return Err(HeadError::Facts(facts.len()));
        }
        self.facts = facts;
        Ok(self)
    }

    /// The head of a table whose times count on `time`.
    pub fn with_time(mut self, time: TimeBase) -> Self {
        self.time = Some(time);
        self
    }

    /// The head of a table of `rows` rows, or fewer where the source finds that out as it reads.
    pub fn with_rows(mut self, rows: u64) -> Self {
        self.rows = Some(rows);
        self
    }

    /// The table's name.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The columns, at least one.
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The facts.
    pub fn facts(&self) -> &[Fact] {
        &self.facts
    }

    /// The clock of the times.
    pub fn time(&self) -> Option<&TimeBase> {
        self.time.as_ref()
    }

    /// The rows, where the source knows how many; at most so many.
    pub fn rows(&self) -> Option<u64> {
        self.rows
    }
}

/// Why a head is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadError {
    /// A table without a column.
    NoColumn,
    /// So many columns, more than [COLUMNS_MAX].
    Columns(usize),
    /// So many facts, more than [FACTS_MAX].
    Facts(usize),
}

impl fmt::Display for HeadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoColumn => write!(f, "no column to export"),
            Self::Columns(n) => write!(f, "{n} columns; an export takes at most {COLUMNS_MAX}"),
            Self::Facts(n) => write!(f, "{n} facts; an export takes at most {FACTS_MAX}"),
        }
    }
}

impl core::error::Error for HeadError {}

/// One piece of a table's rows, at most [PIECE_ROWS_MAX], each with a value per column.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows {
    columns: usize,
    values: Vec<Value>,
}

impl Rows {
    /// An empty piece of the table under `head`.
    pub fn of(head: &Head) -> Self {
        Self { columns: head.columns.len(), values: Vec::new() }
    }

    /// The rows it holds.
    pub fn len(&self) -> usize {
        self.values.len() / self.columns
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The rows it still takes.
    pub fn room(&self) -> usize {
        PIECE_ROWS_MAX - self.len()
    }

    /// Drops the rows, for the next piece.
    pub fn clear(&mut self) {
        self.values.clear();
    }

    /// Adds a row.
    ///
    /// # Errors
    ///
    /// [RowError] for a full piece, or a row without exactly one value per column; the piece stays as it was.
    pub fn push(&mut self, row: impl IntoIterator<Item = Value>) -> Result<(), RowError> {
        if self.room() == 0 {
            return Err(RowError::Full);
        }
        let had = self.values.len();
        self.values.extend(row.into_iter().take(self.columns + 1));
        let given = self.values.len() - had;
        if given == self.columns {
            return Ok(());
        }
        self.values.truncate(had);
        Err(RowError::Values { given, columns: self.columns })
    }

    /// Each row, in order.
    pub fn iter(&self) -> impl Iterator<Item = &[Value]> {
        self.values.chunks_exact(self.columns)
    }
}

/// Why a row is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowError {
    /// The piece holds [PIECE_ROWS_MAX] rows.
    Full,
    /// The row has another number of values than the table has columns; a longer row counts as one more.
    Values { given: usize, columns: usize },
}

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => write!(f, "a piece holds at most {PIECE_ROWS_MAX} rows"),
            Self::Values { given, columns } => write!(f, "a row of {given} values in a table of {columns} columns"),
        }
    }
}

impl core::error::Error for RowError {}

/// A table read in pieces, on the thread it was opened on: a reader of the store does not move to another.
pub trait Source {
    /// What stands above the rows. It does not change while the rows are read.
    fn head(&self) -> &Head;

    /// Puts the next rows into `rows`, which is empty. A piece left empty is the table's end.
    ///
    /// # Errors
    ///
    /// Whatever stops the source from reading.
    fn next(&mut self, rows: &mut Rows) -> Result<(), SourceError>;
}
