//! What rows, columns and cells are counted in.

use exact_units::units::Row;
use exact_units::{Count, Index};

exact_units::unit! {
    /// A count of columns of a table.
    pub struct ColumnPlace = "column", base;
    /// A count of places along an axis of a grid.
    pub struct AxisPlace = "place", base;
    /// A count of cells, of a table or of a grid.
    pub struct GridCell = "cell", base;
}

/// A row by its place in the table's order, 0 the first. It is no time: it has no rate and no date.
pub type RowIndex = Index<Row, u64>;

/// A number of rows, `401 row`.
pub type RowCount = Count<Row, u64>;

/// A column by its place in [Columns](crate::Columns), 0 the first.
pub type ColumnIndex = Index<ColumnPlace, u32>;

/// A place along an axis of a grid, 0 the first.
pub type PlaceIndex = Index<AxisPlace, u32>;

/// A number of cells.
pub type CellCount = Count<GridCell, u64>;
