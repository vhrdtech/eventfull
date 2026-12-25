//! One cell of a block, as a writer reads it.

use eventfull_export_api::{CellState, CellsOwned, Kind, ScalarOwned, ValuesOwned};

/// One cell, or the value of a fact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cell<'a> {
    /// The row has nothing here.
    Empty,
    /// There was a value, and it was not recorded.
    NotRecorded,
    /// Yes or no.
    Bool(bool),
    /// A whole number.
    Int(i128),
    /// `mantissa * 10^exponent`.
    Decimal { mantissa: i128, exponent: i8 },
    /// `num / den`.
    Ratio { num: i128, den: u64 },
    /// A floating-point number of 32 bits.
    F32(f32),
    /// A floating-point number of 64 bits.
    F64(f64),
    /// A text.
    Text(&'a str),
    /// Bytes.
    Bytes(&'a [u8]),
    /// A tick of the track's clock.
    Time(i64),
}

impl<'a> Cell<'a> {
    /// The cell of `row` in a column of `kind`. Past the end of `cells` it is not recorded.
    pub fn of(kind: Kind, cells: &'a CellsOwned, row: usize) -> Self {
        match cells.states.get(row) {
            Some(CellState::Empty) => return Self::Empty,
            Some(CellState::Value) => {}
            None if cells.states.is_empty() => {}
            _ => return Self::NotRecorded,
        }
        Self::value(kind, &cells.values, row).unwrap_or(Self::NotRecorded)
    }

    fn value(kind: Kind, values: &'a ValuesOwned, row: usize) -> Option<Self> {
        Some(match values {
            ValuesOwned::Bool(v) => Self::Bool(*v.get(row)?),
            ValuesOwned::I8(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::U8(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::I16(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::U16(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::I32(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::U32(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::I64(v) if kind == Kind::Time => Self::Time(*v.get(row)?),
            ValuesOwned::I64(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::U64(v) => Self::Int((*v.get(row)?).into()),
            ValuesOwned::I128(v) => Self::Int(*v.get(row)?),
            ValuesOwned::F32(v) => Self::F32(*v.get(row)?),
            ValuesOwned::F64(v) => Self::F64(*v.get(row)?),
            ValuesOwned::Decimal { mantissas, exponents } => {
                Self::Decimal { mantissa: *mantissas.get(row)?, exponent: *exponents.get(row)? }
            }
            ValuesOwned::Ratio { nums, dens } => Self::Ratio { num: *nums.get(row)?, den: *dens.get(row)? },
            ValuesOwned::Bytes { ends, bytes } => {
                let start = row.checked_sub(1).map_or(Some(0), |before| ends.get(before).copied())?;
                let value = bytes.get(usize::try_from(start).ok()?..usize::try_from(*ends.get(row)?).ok()?)?;
                match kind {
                    Kind::Text { .. } => Self::Text(str::from_utf8(value).ok()?),
                    _ => Self::Bytes(value),
                }
            }
            ValuesOwned::Unknown(_) => return None,
        })
    }
}

impl<'a> From<&'a ScalarOwned> for Cell<'a> {
    fn from(value: &'a ScalarOwned) -> Self {
        match value {
            ScalarOwned::Bool(v) => Self::Bool(*v),
            ScalarOwned::Int(v) => Self::Int(*v),
            ScalarOwned::Decimal { mantissa, exponent } => Self::Decimal { mantissa: *mantissa, exponent: *exponent },
            ScalarOwned::Ratio { num, den } => Self::Ratio { num: *num, den: *den },
            ScalarOwned::F64(v) => Self::F64(*v),
            ScalarOwned::Text(v) => Self::Text(v),
            ScalarOwned::Bytes(v) => Self::Bytes(v),
            ScalarOwned::Time(v) => Self::Time(*v),
            ScalarOwned::NotRecorded | ScalarOwned::Unknown(_) => Self::NotRecorded,
        }
    }
}
