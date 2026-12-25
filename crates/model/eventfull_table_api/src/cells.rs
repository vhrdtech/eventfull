//! The rows of tables, in blocks of columns.

use shrink_wrap::prelude::*;

/// The next rows of one table. All of a table comes before the next table.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Block<'i> {
    /// The table's place in the message that described it.
    pub table: u16,
    /// The cells, one entry per column, all of the same length. At most [BLOCK_BYTES_MAX](crate::BLOCK_BYTES_MAX).
    pub columns: RefVec<'i, Cells<'i>>,
}

/// Cells of one column, one after the other.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Cells<'i> {
    /// Whether each cell is missing. None at all where every cell has a value, and always for `F32` and `F64`: there a
    /// missing cell is NaN, and NaN is never a value.
    pub missing: RefVec<'i, bool>,
    /// One per row: 0 or an empty text where the cell is missing.
    pub values: Values<'i>,
}

/// Values of one type, that of the column's kind.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Values<'i> {
    /// Numbers of 8 bits, signed.
    I8(RefVec<'i, i8>),
    /// Numbers of 8 bits, unsigned.
    U8(RefVec<'i, u8>),
    /// Numbers of 16 bits, signed.
    I16(RefVec<'i, i16>),
    /// Numbers of 16 bits, unsigned.
    U16(RefVec<'i, u16>),
    /// Numbers of 32 bits, signed.
    I32(RefVec<'i, i32>),
    /// Numbers of 32 bits, unsigned.
    U32(RefVec<'i, u32>),
    /// Numbers of 64 bits, signed.
    I64(RefVec<'i, i64>),
    /// Numbers of 64 bits, unsigned.
    U64(RefVec<'i, u64>),
    /// Floating point numbers, 32 bits.
    F32(RefVec<'i, f32>),
    /// Floating point numbers, 64 bits.
    F64(RefVec<'i, f64>),
    /// Moments: nanoseconds since 1970 in UTC.
    Dates(RefVec<'i, i64>),
    /// Texts. Text n ends at `ends[n]` and starts where the one before ends. They are data: any UTF-8.
    Texts {
        /// Where each text ends.
        ends: RefVec<'i, u32>,
        /// All texts, one after the other.
        bytes: RefVec<'i, u8>,
    },
    /// Places in the column's list of choices.
    Choices(RefVec<'i, u16>),
}
