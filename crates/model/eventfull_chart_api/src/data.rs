//! Where the numbers of a mark come from.

#[cfg(feature = "std")]
use eventfull_table_api::ValuesOwned;
use eventfull_table_api::{ColumnAt, Stored, Values};
use shrink_wrap::prelude::*;

/// A column that is sent after the drawing, in blocks.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct ColumnInfo {
    /// What its numbers are stored in.
    pub stored: Stored,
    /// How many there are.
    pub rows: u32,
}

/// One number for each row.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Data {
    /// `start + step · row`.
    Even {
        /// The number of row 0.
        start: f64,
        /// From one row to the next. 0: the same number for each row.
        step: f64,
        /// How many rows there are.
        rows: u32,
    },
    /// A column of the drawing, by its place in [Drawing::columns](crate::Drawing::columns).
    Sent(u16),
    /// A column of numbers in a table that the app offered. The app has them already, so they are not sent.
    Offered(ColumnAt),
}

/// The next numbers of one column. The columns come one after the other, each of them whole.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Block<'i> {
    /// The column's place in the drawing.
    pub column: u16,
    /// Numbers of the column's type, at least one, at most [BLOCK_BYTES_MAX](crate::BLOCK_BYTES_MAX).
    pub values: Values<'i>,
}
