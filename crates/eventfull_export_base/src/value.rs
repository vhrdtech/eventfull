//! A cell's value and the kind of a column's values.

use eventfull_time::Tick;

/// One cell, exact as its source holds it.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    /// Nothing belongs here: an empty cell.
    #[default]
    Empty,
    /// A value belongs here and was not recorded, such as samples lost.
    NotRecorded,
    /// Yes or no.
    Bool(bool),
    /// A whole number.
    Int(i128),
    /// `mantissa · 10^exponent`: a fixed-point number with a decimal scale.
    Decimal { mantissa: i128, exponent: i8 },
    /// `num / den`; a `den` of 0 is no number and counts as not recorded.
    Ratio { num: i128, den: u64 },
    /// A single-precision number.
    F32(f32),
    /// A double-precision number.
    F64(f64),
    /// Text.
    Text(String),
    /// Raw bytes, written as hexadecimal digits.
    Bytes(Vec<u8>),
    /// A time, in ticks of the table's [TimeBase](crate::TimeBase).
    Time(Tick),
}

/// What the values of a column are, with the bounds a format needs to say what it cannot hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// [Value::Bool].
    Bool,
    /// [Value::Int] from `min` to `max`.
    Int { min: i128, max: i128 },
    /// [Value::Decimal] of at most `digits_max` digits.
    Decimal { digits_max: u8 },
    /// [Value::Ratio] whose denominator divides `den`.
    Ratio { den: u64 },
    /// [Value::F32].
    F32,
    /// [Value::F64].
    F64,
    /// [Value::Text] of at most `chars_max` characters; `None`: no bound known.
    Text { chars_max: Option<u32> },
    /// [Value::Bytes] of at most `bytes_max` bytes; `None`: no bound known.
    Bytes { bytes_max: Option<u32> },
    /// [Value::Time].
    Time,
}
