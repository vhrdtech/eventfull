//! What a table is: its columns, and the conditions it was made under.

use shrink_wrap::prelude::*;

/// One column of a table.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Column<'i> {
    /// Its name, unlike every other column's of the table: `load current`.
    pub name: &'i str,
    /// The unit of its numbers as a person writes it, `mA`. Empty for none, and for every other kind.
    pub unit: &'i str,
    /// What it is for.
    pub role: Role,
    /// What its cells are.
    pub kind: Kind<'i>,
}

/// What a column is for.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Role {
    /// Set by whoever measured, the others follow it: a wavelength, the load of a sweep. A plot has it across.
    Independent,
    /// Measured, or computed from what was.
    Measured,
    /// How far another column of the same table may be off, plus and minus, in its unit.
    ErrorOf(
        /// The other column's place in the table.
        u16,
    ),
    /// Names a row: `B3`.
    Label,
}

/// What the cells of a column are.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum Kind<'i> {
    /// Numbers in the column's unit.
    Number {
        /// The type they are stored and sent in.
        stored: Stored,
    },
    /// Moments of the calendar: nanoseconds since 1970 in UTC.
    Date,
    /// Texts, each its own.
    Text,
    /// Texts out of a fixed list, in its order: `pass`, `fail`.
    Choice {
        /// The list, each text once.
        choices: RefVec<'i, &'i str>,
    },
}

/// The type of a column's numbers.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Stored {
    /// 8 bits, signed.
    I8,
    /// 8 bits, unsigned.
    U8,
    /// 16 bits, signed.
    I16,
    /// 16 bits, unsigned.
    U16,
    /// 32 bits, signed.
    I32,
    /// 32 bits, unsigned.
    U32,
    /// 64 bits, signed.
    I64,
    /// 64 bits, unsigned.
    U64,
    /// Floating point, 32 bits.
    F32,
    /// Floating point, 64 bits.
    F64,
}

/// A named value that holds for a whole table: `temperature = 85 °C`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Condition<'i> {
    /// Its name, unlike every other's of the table.
    pub name: &'i str,
    /// What it says.
    pub value: ConditionValue<'i>,
}

/// What a condition says.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum ConditionValue<'i> {
    /// A number.
    Number {
        /// The number, finite.
        value: f64,
        /// Its unit, empty for none.
        unit: &'i str,
    },
    /// A text, at most [SENTENCE_MAX](crate::SENTENCE_MAX).
    Text(&'i str),
}

/// A column of one of a message's tables.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct ColumnAt {
    /// The table's place in the message.
    pub table: u16,
    /// The column's place in the table.
    pub column: u16,
}
