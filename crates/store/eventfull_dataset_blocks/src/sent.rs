//! A table as it is sent.

use eventfull_core::Element;
use eventfull_dataset::{
    Column, ColumnIndex, ColumnKind, Columns, Condition, ConditionValue, Conditions, DatasetError, Role, RowIndex, SCAN_ROWS, TableSource,
    Values,
};
use eventfull_table_api::{CellsOwned, ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, Stored, ValuesOwned};

/// The columns of a table, each with the type it is stored in.
///
/// # Errors
///
/// A column of times.
pub fn sent_columns(columns: &Columns) -> Result<Vec<ColumnOwned>, DatasetError> {
    let places = columns.places();
    places.iter().map(|at| column(columns, columns.get(*at)?, &places, false)).collect()
}

/// The columns at `picked` as they go into a step: numbers are 64-bit floats. An error of a column that is not picked is a
/// measured column of its own.
///
/// # Errors
///
/// A column of times, or one the table does not have.
pub fn sent_input_columns(columns: &Columns, picked: &[ColumnIndex]) -> Result<Vec<ColumnOwned>, DatasetError> {
    picked.iter().map(|at| column(columns, columns.get(*at)?, picked, true)).collect()
}

fn column(all: &Columns, column: &Column, picked: &[ColumnIndex], as_floats: bool) -> Result<ColumnOwned, DatasetError> {
    let role = match &column.role {
        Role::Independent => eventfull_table_api::Role::Independent,
        Role::Measured => eventfull_table_api::Role::Measured,
        Role::Label => eventfull_table_api::Role::Label,
        Role::ErrorOf(of) => {
            let of = all.find(of)?;
            let place = picked.iter().position(|at| *at == of).and_then(|at| u16::try_from(at).ok());
            place.map_or(eventfull_table_api::Role::Measured, eventfull_table_api::Role::ErrorOf)
        }
    };
    let kind = match &column.kind {
        ColumnKind::Number { .. } if as_floats => KindOwned::Number { stored: Stored::F64 },
        ColumnKind::Number { stored } => KindOwned::Number { stored: sent_element(column, *stored)? },
        ColumnKind::Date => KindOwned::Date,
        ColumnKind::Text => KindOwned::Text,
        ColumnKind::Choice(choices) => KindOwned::Choice { choices: choices.iter().map(|text| text.to_string()).collect() },
        ColumnKind::Time(_) => return Err(refused(column, "a value that can be sent")),
    };
    Ok(ColumnOwned {
        name: column.name.clone(),
        unit: column.unit.symbol().to_owned(),
        role,
        kind,
    })
}

fn sent_element(column: &Column, stored: Element) -> Result<Stored, DatasetError> {
    Ok(match stored {
        Element::I8 => Stored::I8,
        Element::U8 => Stored::U8,
        Element::I16 => Stored::I16,
        Element::U16 => Stored::U16,
        Element::I32 => Stored::I32,
        Element::U32 => Stored::U32,
        Element::I64 => Stored::I64,
        Element::U64 => Stored::U64,
        Element::F32 => Stored::F32,
        Element::F64 => Stored::F64,
        Element::ComplexI16 | Element::ComplexF32 | Element::Bool => return Err(refused(column, "one real number a cell")),
    })
}

fn refused(column: &Column, asked: &'static str) -> DatasetError {
    DatasetError::Kind { column: column.name.clone(), holds: column.kind.holds(), asked }
}

/// The conditions of a table.
pub fn sent_conditions(conditions: &Conditions) -> Vec<ConditionOwned> {
    let sent = |condition: &Condition| ConditionOwned {
        name: condition.name.clone(),
        value: match &condition.value {
            ConditionValue::Number { value, unit } => ConditionValueOwned::Number { value: *value, unit: unit.symbol().to_owned() },
            ConditionValue::Text(text) => ConditionValueOwned::Text(text.clone()),
        },
    };
    conditions.iter().map(sent).collect()
}

/// The cells `values` of `column` as they go into a step: numbers as 64-bit floats.
///
/// # Errors
///
/// Times, or cells that are not of the column.
pub fn sent_values(column: &Column, values: &Values) -> Result<CellsOwned, DatasetError> {
    /// Each value, 0 where there is none, and which ones there are not.
    fn split<S, T: Default>(cells: &[Option<S>], value: impl Fn(&S) -> Option<T>) -> (Vec<bool>, Vec<T>) {
        let values: Vec<Option<T>> = cells.iter().map(|cell| cell.as_ref().and_then(&value)).collect();
        let missing = values.iter().map(Option::is_none).collect::<Vec<_>>();
        let missing = if missing.contains(&true) { missing } else { Vec::new() };
        (missing, values.into_iter().map(Option::unwrap_or_default).collect())
    }
    if !values.fit(&column.kind) {
        return Err(refused(column, "the cells of a column"));
    }
    match (&column.kind, values) {
        (_, Values::Numbers(numbers)) => Ok(CellsOwned::numbers(numbers.clone())),
        (_, Values::Dates(dates)) => {
            let (missing, dates) = split(dates, |date| Some(date.raw()));
            Ok(CellsOwned { missing, values: ValuesOwned::Dates(dates) })
        }
        (ColumnKind::Choice(choices), Values::Texts(texts)) => {
            let place = |text: &_| choices.iter().position(|choice| choice == text).and_then(|at| u16::try_from(at).ok());
            let (missing, places) = split(texts, place);
            Ok(CellsOwned { missing, values: ValuesOwned::Choices(places) })
        }
        (_, Values::Texts(texts)) => {
            let sent = CellsOwned::texts(texts.iter().map(Option::as_deref));
            sent.ok_or_else(|| refused(column, "less than 4 GiB of text at once"))
        }
        (_, Values::Times(_)) => Err(refused(column, "a value that can be sent")),
    }
}

/// The rows of a table as they go into a step, a part at a time.
///
/// A table that grows is read up to the rows it had when this was made.
pub struct SentRows<'a> {
    table: &'a dyn TableSource,
    columns: Vec<ColumnIndex>,
    from: u64,
    to: u64,
}

impl<'a> SentRows<'a> {
    /// The rows of the columns at `picked`.
    pub fn new(table: &'a dyn TableSource, picked: Vec<ColumnIndex>) -> Self {
        Self { table, columns: picked, from: 0, to: table.row_count().get() }
    }

    /// How many rows there are in all: what a request names.
    pub const fn rows(&self) -> u64 {
        self.to
    }

    /// The next rows, a list of cells per column; none after the last one.
    ///
    /// # Errors
    ///
    /// They were not read, or a column can't be sent.
    pub fn next_rows(&mut self) -> Result<Option<Vec<CellsOwned>>, DatasetError> {
        if self.from >= self.to {
            return Ok(None);
        }
        let end = self.from.saturating_add(SCAN_ROWS.get()).min(self.to);
        let page = self.table.rows(&self.columns, RowIndex::new(self.from)..RowIndex::new(end))?;
        self.from = end;
        let all = self.table.columns();
        let cells = page.columns().iter().map(|(at, values)| sent_values(all.get(*at)?, values));
        cells.collect::<Result<_, _>>().map(Some)
    }
}
