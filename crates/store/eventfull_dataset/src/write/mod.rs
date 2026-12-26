//! Tables and grids written into a store (DATA-1): one run with a clock of rows, its description at the path.
//!
//! [TableWriter] writes a table row by row or by blocks, and the table is listed from its first moment. [TableDraft] writes
//! one that [list_tables] lists once it is whole, with the others of its file. [write_grid] writes
//! a grid a tile at a time, and the grid is listed once it is whole. Nothing here is a second way to store numbers: a
//! column is a track of the run, a grid's quantity too.
//!
//! # What a run holds
//!
//! One clock of [Clock::places](eventfull_time::Clock::places). Row `n` is its tick `n`, from 0. Each column is a track,
//! its label the column's name:
//!
//! | Column | Track | A cell | A missing cell |
//! |---|---|---|---|
//! | numbers | series of the column's element, a sample a tick | the sample | NaN; in integers a sample flagged [MISSING_FLAG] |
//! | dates | events, numbers of `I64` | nanoseconds since 1970 in UTC | no item |
//! | times | events, numbers of `I64` | the tick on the clock the column names | no item |
//! | choices | events, numbers of `U32` | its place in the column's list | no item |
//! | texts | events, plain bytes | UTF-8, 0 bytes for an empty text | no item |
//!
//! Numbers of an events track are little-endian, as everywhere in ww_tape. The number under a flagged sample says nothing.
//! It repeats a number of the column where one was written before, so that the summaries' least and greatest stay those of
//! real cells; before the first one it may be 0. A reader looks into a summary's samples where one of them is flagged. An
//! integer column is never widened to `f64`: its track is there, with its element, before the first cell is.
//!
//! A unit is written as the path of a type reference without a bundle: its symbol, `mA`, which need not be one that a
//! registry knows.
//!
//! A grid has a grid track per quantity, each with one time step at tick 0, of `f64`; two channels, real and imaginary, for a
//! complex one. A missing cell is NaN. An axis' places are integers times a scale of the track's definition.

mod axes;
mod columns;
mod error;
mod grid;
mod place;
mod table;

use crate::RowCount;
pub(crate) use columns::is_first_track;
pub use columns::{MISSING_FLAG, TEXT_BYTES_MAX};
pub use error::WriteError;
pub use grid::{GRID_CELLS_MAX, NewGrid, write_grid};
pub use table::{NewTable, TableDraft, TableWriter, WholeTable, list_tables};

/// The most rows after its last cell that a table without a column of numbers has: nothing in the file stands for them but
/// their count, which a reader does not take from a file without a limit.
pub(crate) const ROWS_WITHOUT_CELL_MAX: RowCount = RowCount::new(1 << 20);
