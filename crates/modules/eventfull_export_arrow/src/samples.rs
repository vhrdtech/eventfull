//! Samples taken apart into a column per channel.

use std::sync::Arc;

use arrow_array::{
    ArrayRef, Float32Array, Float64Array, Int8Array, Int16Array, Int32Array, Int64Array, UInt8Array, UInt16Array, UInt32Array, UInt64Array,
};
use arrow_schema::DataType;
use eventfull_export_module::api::{Stored, ValuesOwned};
use eventfull_export_module::{Result, bad_block};

/// The type of a column of `stored` samples; none for one this version does not know.
pub(crate) const fn type_of(stored: Stored) -> Option<DataType> {
    Some(match stored {
        Stored::I8 => DataType::Int8,
        Stored::U8 => DataType::UInt8,
        Stored::I16 => DataType::Int16,
        Stored::U16 => DataType::UInt16,
        Stored::I24 | Stored::I32 => DataType::Int32,
        Stored::U32 => DataType::UInt32,
        Stored::I64 => DataType::Int64,
        Stored::U64 => DataType::UInt64,
        Stored::F32 => DataType::Float32,
        Stored::F64 => DataType::Float64,
        Stored::Unknown(_) => return None,
    })
}

/// A column without samples of `stored`.
pub(crate) const fn empty(stored: Stored) -> ValuesOwned {
    match stored {
        Stored::I8 => ValuesOwned::I8(Vec::new()),
        Stored::U8 => ValuesOwned::U8(Vec::new()),
        Stored::I16 => ValuesOwned::I16(Vec::new()),
        Stored::U16 => ValuesOwned::U16(Vec::new()),
        Stored::I24 | Stored::I32 => ValuesOwned::I32(Vec::new()),
        Stored::U32 => ValuesOwned::U32(Vec::new()),
        Stored::I64 => ValuesOwned::I64(Vec::new()),
        Stored::U64 => ValuesOwned::U64(Vec::new()),
        Stored::F32 => ValuesOwned::F32(Vec::new()),
        Stored::F64 => ValuesOwned::F64(Vec::new()),
        Stored::Unknown(n) => ValuesOwned::Unknown(n),
    }
}

/// Adds `frames` frames of `values` from frame `from` on to `columns`, one for each channel.
pub(crate) fn split(values: &ValuesOwned, (from, frames): (usize, usize), columns: &mut [ValuesOwned]) -> Result<()> {
    let channels = columns.len();
    macro_rules! split {
        ($variant:ident, $values:expr) => {
            for (n, column) in columns.iter_mut().enumerate() {
                let ValuesOwned::$variant(column) = column else {
                    return Err(bad_block("Samples of another type than the request said."));
                };
                column.extend($values.iter().skip(from * channels + n).step_by(channels).take(frames).copied());
            }
        };
    }
    match values {
        ValuesOwned::I8(v) => split!(I8, v),
        ValuesOwned::U8(v) => split!(U8, v),
        ValuesOwned::I16(v) => split!(I16, v),
        ValuesOwned::U16(v) => split!(U16, v),
        ValuesOwned::I32(v) => split!(I32, v),
        ValuesOwned::U32(v) => split!(U32, v),
        ValuesOwned::I64(v) => split!(I64, v),
        ValuesOwned::U64(v) => split!(U64, v),
        ValuesOwned::F32(v) => split!(F32, v),
        ValuesOwned::F64(v) => split!(F64, v),
        _ => return Err(bad_block("Samples of another type than the request said.")),
    }
    Ok(())
}

/// `values` as a column; its memory is not copied.
pub(crate) fn array(values: ValuesOwned) -> Result<ArrayRef> {
    Ok(match values {
        ValuesOwned::I8(v) => Arc::new(Int8Array::from(v)),
        ValuesOwned::U8(v) => Arc::new(UInt8Array::from(v)),
        ValuesOwned::I16(v) => Arc::new(Int16Array::from(v)),
        ValuesOwned::U16(v) => Arc::new(UInt16Array::from(v)),
        ValuesOwned::I32(v) => Arc::new(Int32Array::from(v)),
        ValuesOwned::U32(v) => Arc::new(UInt32Array::from(v)),
        ValuesOwned::I64(v) => Arc::new(Int64Array::from(v)),
        ValuesOwned::U64(v) => Arc::new(UInt64Array::from(v)),
        ValuesOwned::F32(v) => Arc::new(Float32Array::from(v)),
        ValuesOwned::F64(v) => Arc::new(Float64Array::from(v)),
        _ => return Err(bad_block("Samples of another type than the request said.")),
    })
}
