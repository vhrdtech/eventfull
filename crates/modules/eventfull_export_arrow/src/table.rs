//! Rows of cells as typed columns.

use std::sync::Arc;

use arrow_array::ArrayRef;
use arrow_array::builder::{
    BinaryBuilder, BooleanBuilder, DurationNanosecondBuilder, Float32Builder, Float64Builder, Int64Builder, StringBuilder,
    TimestampNanosecondBuilder, UInt64Builder,
};
use arrow_schema::{DataType, Field, TimeUnit};
use eventfull_export_module::api::{CellsOwned, ColumnOwned, Kind, LossKind, LossOwned, Place, Role};
use eventfull_export_module::text::Wording;
use eventfull_export_module::{Cell, Result, bad_block};

use crate::plan::{Names, described};
use crate::times::Times;
use crate::told::fraction;

/// The column of the time a row starts at.
const START: &str = "start";
/// The column of how long a row lasts.
const DURATION: &str = "duration";
/// The columns named by the format.
pub(crate) const OWN: [&str; 2] = [START, DURATION];
/// The time zone of moments.
const UTC: &str = "UTC";
/// Bytes a cell of a fixed size takes at most, with its bit of validity.
pub(crate) const CELL_BYTES: usize = 9;

/// How a column of the request is written.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Column {
    kind: Kind,
    how: How,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// As the start of the row, from the start of the run.
    Start,
    /// As the length of the row, whose start is in the column `start`.
    Duration {
        start: usize,
    },
    /// As a time from the start of the run.
    Since,
    /// As a moment in UTC.
    Moment,
    Bool,
    Int,
    UInt,
    F32,
    F64,
    /// As text: also numbers that no type of Arrow holds exactly.
    Text,
    Bytes,
}

/// How each of `columns` is written, their times on `times`.
pub(crate) fn columns(columns: &[ColumnOwned], times: &Times) -> Vec<Column> {
    let first = |role| columns.iter().position(|column| column.role == role && column.kind == Kind::Time);
    let (start, end) = (first(Role::Start), first(Role::End));
    let of = |(n, column): (usize, &ColumnOwned)| Column { kind: column.kind, how: how((n, column), (start, end), times) };
    columns.iter().enumerate().map(of).collect()
}

fn how((n, column): (usize, &ColumnOwned), (start, end): (Option<usize>, Option<usize>), times: &Times) -> How {
    match column.kind {
        Kind::Time if start == Some(n) => How::Start,
        Kind::Time => match start {
            Some(start) if end == Some(n) => How::Duration { start },
            _ if times.has_date() => How::Moment,
            _ => How::Since,
        },
        Kind::Bool => How::Bool,
        Kind::Int { min, max } if min >= i64::MIN.into() && max <= i64::MAX.into() => How::Int,
        Kind::Int { min, max } if min >= 0 && max <= u64::MAX.into() => How::UInt,
        Kind::F32 => How::F32,
        Kind::F64 => How::F64,
        Kind::Bytes { .. } => How::Bytes,
        _ => How::Text,
    }
}

/// The field of `column`, which is written as `of` says.
pub(crate) fn field(column: &ColumnOwned, of: &Column, names: &mut Names) -> Field {
    let nanos = DataType::Duration(TimeUnit::Nanosecond);
    let name = match of.how {
        How::Start => return described(START, nanos, ("", "From the start of the run to the start of the row.")),
        How::Duration { .. } => return described(DURATION, nanos, ("", "How long it lasts; null while it is still open.")),
        _ => names.free(&column.name),
    };
    let kind = match of.how {
        How::Start | How::Duration { .. } | How::Since => nanos,
        How::Moment => DataType::Timestamp(TimeUnit::Nanosecond, Some(UTC.into())),
        How::Bool => DataType::Boolean,
        How::Int => DataType::Int64,
        How::UInt => DataType::UInt64,
        How::F32 => DataType::Float32,
        How::F64 => DataType::Float64,
        How::Text => DataType::Utf8,
        How::Bytes => DataType::Binary,
    };
    described(&name, kind, (&column.unit, &column.description))
}

/// What `columns` do not hold exactly.
pub(crate) fn losses(columns: &[Column]) -> Vec<LossOwned> {
    let is_number = |column: &Column| matches!(column.kind, Kind::Int { .. } | Kind::Decimal { .. } | Kind::Ratio { .. });
    let as_text = (0_u16..)
        .zip(columns)
        .find(|(_, column)| column.how == How::Text && is_number(column))
        .map(|(part, _)| LossOwned {
            place: Place::Part { track: 0, part },
            kind: LossKind::AsText,
            text: "Numbers that may not fit 64 bits, decimals and fractions are written as text, with every digit.".to_owned(),
        });
    let nulls = LossOwned {
        place: Place::Export,
        kind: LossKind::NotHeld,
        text: "A cell that is empty and one that was not recorded are both null.".to_owned(),
    };
    as_text.into_iter().chain([nulls]).collect()
}

/// A time beyond the 64 bits of nanoseconds a column holds.
pub(crate) struct OutOfRange;

/// The rows of a batch, column by column.
pub(crate) struct Rows(Vec<Cells>);

/// The cells of one column.
enum Cells {
    Bool(BooleanBuilder),
    Int(Int64Builder),
    UInt(UInt64Builder),
    F32(Float32Builder),
    F64(Float64Builder),
    Text(StringBuilder),
    Bytes(BinaryBuilder),
    Nanos(DurationNanosecondBuilder),
    Moment(TimestampNanosecondBuilder),
}

impl Cells {
    fn of(column: &Column) -> Self {
        match column.how {
            How::Start | How::Duration { .. } | How::Since => Self::Nanos(DurationNanosecondBuilder::new()),
            How::Moment => Self::Moment(TimestampNanosecondBuilder::new()),
            How::Bool => Self::Bool(BooleanBuilder::new()),
            How::Int => Self::Int(Int64Builder::new()),
            How::UInt => Self::UInt(UInt64Builder::new()),
            How::F32 => Self::F32(Float32Builder::new()),
            How::F64 => Self::F64(Float64Builder::new()),
            How::Text => Self::Text(StringBuilder::new()),
            How::Bytes => Self::Bytes(BinaryBuilder::new()),
        }
    }

    fn array(&mut self) -> ArrayRef {
        match self {
            Self::Bool(cells) => Arc::new(cells.finish()),
            Self::Int(cells) => Arc::new(cells.finish()),
            Self::UInt(cells) => Arc::new(cells.finish()),
            Self::F32(cells) => Arc::new(cells.finish()),
            Self::F64(cells) => Arc::new(cells.finish()),
            Self::Text(cells) => Arc::new(cells.finish()),
            Self::Bytes(cells) => Arc::new(cells.finish()),
            Self::Nanos(cells) => Arc::new(cells.finish()),
            Self::Moment(cells) => Arc::new(cells.finish().with_timezone(UTC)),
        }
    }
}

impl Rows {
    pub(crate) fn new(columns: &[Column]) -> Self {
        Self(columns.iter().map(Cells::of).collect())
    }

    /// The columns, which are empty then.
    pub(crate) fn take(&mut self) -> Vec<ArrayRef> {
        self.0.iter_mut().map(Cells::array).collect()
    }

    /// Adds row `row` of `cells`; the bytes of its texts, and how many of its times are out of range and so null.
    pub(crate) fn push(&mut self, columns: &[Column], (cells, row): (&[CellsOwned], usize), times: &Times) -> Result<(usize, u64)> {
        let (mut bytes, mut lost) = (0, 0);
        for ((n, column), into) in columns.iter().enumerate().zip(&mut self.0) {
            let at = |n: usize| cells.get(n).map_or(Cell::NotRecorded, |cells| Cell::of(column.kind, cells, row));
            let start = match column.how {
                How::Duration { start } => at(start),
                _ => Cell::Empty,
            };
            match into.push((at(n), start), column.how, times)? {
                Ok(held) => bytes += held,
                Err(OutOfRange) => lost += 1,
            }
        }
        Ok((bytes, lost))
    }
}

impl Cells {
    /// Adds `cell`, of a row whose start is `start`; the bytes of its text.
    fn push(&mut self, (cell, start): (Cell<'_>, Cell<'_>), how: How, times: &Times) -> Result<core::result::Result<usize, OutOfRange>> {
        match (self, cell) {
            (cells, Cell::Empty | Cell::NotRecorded) => cells.null(),
            (Self::Bool(cells), Cell::Bool(yes)) => cells.append_value(yes),
            (Self::Int(cells), Cell::Int(n)) => cells.append_value(i64::try_from(n).map_err(bad_block_of)?),
            (Self::UInt(cells), Cell::Int(n)) => cells.append_value(u64::try_from(n).map_err(bad_block_of)?),
            (Self::F32(cells), Cell::F32(v)) => cells.append_value(v),
            (Self::F64(cells), Cell::F64(v)) => cells.append_value(v),
            (Self::Bytes(cells), Cell::Bytes(bytes)) => {
                cells.append_value(bytes);
                return Ok(Ok(bytes.len()));
            }
            (Self::Text(cells), cell) => {
                let text = text(cell);
                cells.append_value(&text);
                return Ok(Ok(text.len()));
            }
            (Self::Nanos(cells), Cell::Time(tick)) => {
                let nanos = match (how, start) {
                    (How::Duration { .. }, Cell::Time(start)) => times.between(start, tick),
                    (How::Duration { .. }, _) => {
                        cells.append_null();
                        return Ok(Ok(0));
                    }
                    _ => times.since_start(tick),
                };
                cells.append_option(nanos);
                return Ok(nanos.map(|_| 0).ok_or(OutOfRange));
            }
            (Self::Moment(cells), Cell::Time(tick)) => {
                let nanos = times.since_epoch(tick);
                cells.append_option(nanos);
                return Ok(nanos.map(|_| 0).ok_or(OutOfRange));
            }
            _ => return Err(bad_block("A cell of another kind than its column.")),
        }
        Ok(Ok(0))
    }

    fn null(&mut self) {
        match self {
            Self::Bool(cells) => cells.append_null(),
            Self::Int(cells) => cells.append_null(),
            Self::UInt(cells) => cells.append_null(),
            Self::F32(cells) => cells.append_null(),
            Self::F64(cells) => cells.append_null(),
            Self::Text(cells) => cells.append_null(),
            Self::Bytes(cells) => cells.append_null(),
            Self::Nanos(cells) => cells.append_null(),
            Self::Moment(cells) => cells.append_null(),
        }
    }
}

fn bad_block_of(error: core::num::TryFromIntError) -> eventfull_export_module::api::ExportErrorOwned {
    bad_block(format!("A number outside of its column's bounds: {error}."))
}

/// `cell` with every digit: a fraction as `1/3`.
fn text(cell: Cell<'_>) -> String {
    match cell {
        Cell::Text(text) => text.to_owned(),
        Cell::Ratio { num, den } => fraction(num, den),
        cell => Wording::of_export().exact().text(cell).unwrap_or_default(),
    }
}
