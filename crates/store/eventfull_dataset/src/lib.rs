//! Tables and grids that have no place in time (DATA-1).
//!
//! - [Columns]: the [Column]s of a table in order, each with its [ColumnKind], [Unit] and [Role].
//! - [Conditions]: named values that hold for the whole of it, `temperature = 85 °C`.
//! - [TableSource]: a table to read, whatever holds it. A read gives a [Page] of [Values]: a range of rows, every nth
//!   row, rows picked one by one ([TableSource::picked]), or the rows that keep each peak ([TableSource::reduced]). [scan] shows a whole table a part at a time, and
//!   [ColumnFacts] say a column's range.
//! - [HeldTable]: a table whose rows are in memory: a cut through a grid, a difference of two tables, a paste.
//! - [GridSource]: a grid to read: its [Axis]es, its quantity, and its cells by [CellBox].
//! - [stored]: what a project keeps at a path under `data/`: the run with the cells, the columns and the conditions.
//! - [TableWriter] and [write_grid]: a table and a grid put into a store.
//! - [open]: a table or grid kept in a project.
//! - [RowSet]: rows picked, as few ranges as they need.
//!
//! # Rows
//!
//! A [RowIndex] is a place in an order. It has no rate, no duration and no date, so nothing here takes a row for a time.
//! A column may hold times ([ColumnKind::Time]): then each cell is a tick of the clock the column names.
//!
//! # Missing cells
//!
//! A cell of any kind can be missing. In a column of numbers it reads as NaN, in every other as `None`, and
//! [Cell::Missing] says it for all of them. NaN is never a value; an infinity is one, though no plot has a place for it.
//!
//! # Feature `fakes`
//!
//! `MemoryTable` and `MemoryGrid` stand in for a stored table and grid in tests: made-up data that grows, breaks and
//! counts its reads on demand.

mod condition;
mod counts;
mod error;
mod facts;
mod grid;
mod held;
#[cfg(feature = "fakes")]
mod memory;
mod model;
mod page;
mod read;
mod rows;
mod source;
pub mod stored;
mod unit;
mod values;
mod write;

pub use condition::{Condition, ConditionValue, Conditions};
pub use counts::{CellCount, ColumnIndex, ColumnPlace, GridCell, PlaceIndex, RowCount, RowIndex};
pub use error::{DatasetError, StoreFailure};
pub use facts::{ColumnFacts, Order};
pub use grid::{AXES_MAX, Axis, AxisPlace, CellBox, GridSource, Parts, Places, Quantity, ReadPart};
pub use held::HeldTable;
#[cfg(feature = "fakes")]
pub use memory::{MemoryGrid, MemoryTable};
pub use model::{COLUMNS_MAX, Column, ColumnKind, Columns, NAME_BYTES_MAX, Role};
pub use page::{CELLS_MAX, Page, READ_BYTES_MAX};
pub use read::{OpenDataset, StoredCells, StoredRows, open, open_version, unlisted_runs};
pub use rows::RowSet;
pub use source::{SCAN_ROWS, TableSource, TableState, scan};
pub use unit::Unit;
pub use values::{Cell, Date, Values};
pub use write::{
    GRID_CELLS_MAX, MISSING_FLAG, NewGrid, NewTable, TEXT_BYTES_MAX, TableDraft, TableWriter, WholeTable, WriteError, list_tables,
    write_grid,
};
