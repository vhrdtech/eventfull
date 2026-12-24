//! The blocks of a table, built row by row.

use core::error::Error;
use core::fmt;

use eventfull_export_api::{BLOCK_BYTES_MAX, CellState, CellsOwned, ColumnOwned, DataOwned, IntType, Kind, ValuesOwned};
use eventfull_export_module::Cell;

/// Rows of a block after which it is full.
pub const PIECE_ROWS_MAX: usize = 4096;
/// Bytes of a block after which it is full, and the most of one row: so a block never passes what the contract allows.
pub const ROW_BYTES_MAX: usize = BLOCK_BYTES_MAX / 2;

/// The rows of the next block of a table.
#[derive(Debug, Clone)]
pub struct Rows {
    columns: Vec<Building>,
    rows: usize,
    size: usize,
}

/// A column being filled.
#[derive(Debug, Clone)]
struct Building {
    kind: Kind,
    cells: CellsOwned,
}

/// A row that does not fit its table: a fault of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowError {
    /// It has another number of cells than there are columns.
    Cells {
        /// Its cells.
        cells: usize,
        /// The columns.
        columns: usize,
    },
    /// A cell is not of its column's kind.
    Kind {
        /// The column.
        column: usize,
    },
    /// A value is outside the bounds of its column's kind.
    Bounds {
        /// The column.
        column: usize,
    },
    /// The row is larger than [ROW_BYTES_MAX].
    TooLarge {
        /// Its bytes.
        size: usize,
    },
}

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cells { cells, columns } => write!(f, "a row of {cells} cells in a table of {columns} columns"),
            Self::Kind { column } => write!(f, "a cell of column {column} is not of the column's kind"),
            Self::Bounds { column } => write!(f, "a value of column {column} is outside the column's bounds"),
            Self::TooLarge { size } => write!(f, "a row of {size} bytes, more than {ROW_BYTES_MAX}"),
        }
    }
}

impl Error for RowError {}

impl Rows {
    /// No rows of a table of `columns` yet.
    pub fn new(columns: &[ColumnOwned]) -> Self {
        let columns = columns.iter().map(|column| Building { kind: column.kind, cells: none(column.kind) });
        Self { columns: columns.collect(), rows: 0, size: 0 }
    }

    /// Rows so far.
    pub const fn len(&self) -> usize {
        self.rows
    }

    /// Whether there are none.
    pub const fn is_empty(&self) -> bool {
        self.rows == 0
    }

    /// Whether the block is large enough to be given on.
    pub const fn is_full(&self) -> bool {
        self.rows >= PIECE_ROWS_MAX || self.size > ROW_BYTES_MAX
    }

    /// Adds a row: a cell for each column. A row that does not fit is not added.
    ///
    /// # Errors
    ///
    /// [RowError] when it does not fit the table.
    pub fn push(&mut self, row: &[Cell<'_>]) -> Result<(), RowError> {
        if row.len() != self.columns.len() {
            return Err(RowError::Cells { cells: row.len(), columns: self.columns.len() });
        }
        let mut size = 0;
        for (n, (column, cell)) in self.columns.iter().zip(row).enumerate() {
            match fits(column.kind, *cell) {
                Some(true) => size += bytes(*cell),
                Some(false) => return Err(RowError::Bounds { column: n }),
                None => return Err(RowError::Kind { column: n }),
            }
        }
        if size > ROW_BYTES_MAX {
            return Err(RowError::TooLarge { size });
        }
        for (column, cell) in self.columns.iter_mut().zip(row) {
            column.push(*cell, self.rows);
        }
        self.rows += 1;
        self.size += size;
        Ok(())
    }

    /// The rows as a block, and none left here; nothing where there are none.
    pub fn take(&mut self) -> Option<DataOwned> {
        if self.is_empty() {
            return None;
        }
        (self.rows, self.size) = (0, 0);
        let columns = self.columns.iter_mut();
        Some(DataOwned::Table(
            columns.map(|column| core::mem::replace(&mut column.cells, none(column.kind))).collect(),
        ))
    }
}

impl Building {
    /// Adds `cell`, which fits, behind `rows` others. The states are written down from the first cell without a value.
    fn push(&mut self, cell: Cell<'_>, rows: usize) {
        let state = match cell {
            Cell::Empty => CellState::Empty,
            Cell::NotRecorded => CellState::NotRecorded,
            _ => CellState::Value,
        };
        if state != CellState::Value && self.cells.states.is_empty() {
            self.cells.states = vec![CellState::Value; rows];
            self.cells.states.push(state);
        } else if !self.cells.states.is_empty() {
            self.cells.states.push(state);
        }
        add(&mut self.cells.values, cell);
    }
}

/// No cells of `kind`.
fn none(kind: Kind) -> CellsOwned {
    let values = match kind {
        Kind::Bool => ValuesOwned::Bool(vec![]),
        Kind::Int { min, max } => match IntType::of(min, max) {
            IntType::U8 => ValuesOwned::U8(vec![]),
            IntType::I8 => ValuesOwned::I8(vec![]),
            IntType::U16 => ValuesOwned::U16(vec![]),
            IntType::I16 => ValuesOwned::I16(vec![]),
            IntType::U32 => ValuesOwned::U32(vec![]),
            IntType::I32 => ValuesOwned::I32(vec![]),
            IntType::U64 => ValuesOwned::U64(vec![]),
            IntType::I64 => ValuesOwned::I64(vec![]),
            IntType::I128 => ValuesOwned::I128(vec![]),
        },
        Kind::Decimal { .. } => ValuesOwned::Decimal { mantissas: vec![], exponents: vec![] },
        Kind::Ratio { .. } => ValuesOwned::Ratio { nums: vec![], dens: vec![] },
        Kind::F32 => ValuesOwned::F32(vec![]),
        Kind::F64 => ValuesOwned::F64(vec![]),
        Kind::Text { .. } | Kind::Bytes { .. } => ValuesOwned::Bytes { ends: vec![], bytes: vec![] },
        Kind::Time => ValuesOwned::I64(vec![]),
        Kind::Unknown(n) => ValuesOwned::Unknown(n),
    };
    CellsOwned { states: vec![], values }
}

/// Whether `cell` is within the bounds of `kind`; none where it is of another kind.
fn fits(kind: Kind, cell: Cell<'_>) -> Option<bool> {
    let within = |max: Option<u32>, len: usize| max.is_none_or(|max| u32::try_from(len).is_ok_and(|len| len <= max));
    match (kind, cell) {
        (Kind::Unknown(_), _) => None,
        (_, Cell::Empty | Cell::NotRecorded)
        | (Kind::Bool, Cell::Bool(_))
        | (Kind::F32, Cell::F32(_))
        | (Kind::F64, Cell::F64(_))
        | (Kind::Time, Cell::Time(_)) => Some(true),
        (Kind::Int { min, max }, Cell::Int(n)) => Some((min..=max).contains(&n)),
        (Kind::Decimal { digits_max }, Cell::Decimal { mantissa, .. }) => {
            Some(10_u128.checked_pow(digits_max.into()).is_none_or(|bound| mantissa.unsigned_abs() < bound))
        }
        (Kind::Ratio { den: all }, Cell::Ratio { den, .. }) => Some(den != 0 && all.is_multiple_of(den)),
        (Kind::Text { chars_max }, Cell::Text(text)) => Some(within(chars_max, text.chars().count())),
        (Kind::Bytes { bytes_max }, Cell::Bytes(bytes)) => Some(within(bytes_max, bytes.len())),
        _ => None,
    }
}

/// The most bytes `cell` takes in a block, its state included. An empty one takes as much as the widest number.
const fn bytes(cell: Cell<'_>) -> usize {
    match cell {
        Cell::Bool(_) => 2,
        Cell::F32(_) => 5,
        Cell::F64(_) | Cell::Time(_) => 9,
        Cell::Int(_) | Cell::Decimal { .. } => 18,
        Cell::Ratio { .. } | Cell::Empty | Cell::NotRecorded => 25,
        Cell::Text(text) => 5 + text.len(),
        Cell::Bytes(bytes) => 5 + bytes.len(),
    }
}

/// Adds the value of `cell`, which fits; 0 or an empty text for one without.
fn add(values: &mut ValuesOwned, cell: Cell<'_>) {
    let whole = match cell {
        Cell::Int(n) => n,
        Cell::Time(at) => at.into(),
        _ => 0,
    };
    // the cell is within the bounds the type was chosen for
    macro_rules! int {
        ($v:expr) => {
            $v.push(whole.try_into().unwrap_or_default())
        };
    }
    match values {
        ValuesOwned::Bool(v) => v.push(cell == Cell::Bool(true)),
        ValuesOwned::I8(v) => int!(v),
        ValuesOwned::U8(v) => int!(v),
        ValuesOwned::I16(v) => int!(v),
        ValuesOwned::U16(v) => int!(v),
        ValuesOwned::I32(v) => int!(v),
        ValuesOwned::U32(v) => int!(v),
        ValuesOwned::I64(v) => int!(v),
        ValuesOwned::U64(v) => int!(v),
        ValuesOwned::I128(v) => v.push(whole),
        ValuesOwned::F32(v) => v.push(if let Cell::F32(x) = cell { x } else { 0.0 }),
        ValuesOwned::F64(v) => v.push(if let Cell::F64(x) = cell { x } else { 0.0 }),
        ValuesOwned::Decimal { mantissas, exponents } => {
            let (mantissa, exponent) = if let Cell::Decimal { mantissa, exponent } = cell {
                (mantissa, exponent)
            } else {
                (0, 0)
            };
            mantissas.push(mantissa);
            exponents.push(exponent);
        }
        ValuesOwned::Ratio { nums, dens } => {
            let (num, den) = if let Cell::Ratio { num, den } = cell { (num, den) } else { (0, 1) };
            nums.push(num);
            dens.push(den);
        }
        ValuesOwned::Bytes { ends, bytes } => {
            match cell {
                Cell::Text(text) => bytes.extend_from_slice(text.as_bytes()),
                Cell::Bytes(value) => bytes.extend_from_slice(value),
                _ => {}
            }
            // a block holds far less than 4 GiB
            ends.push(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
        }
        ValuesOwned::Unknown(_) => {}
    }
}
