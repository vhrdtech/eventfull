//! What came, as a table.

use std::sync::Arc;

use eventfull_core::Element;
use eventfull_dataset::{Cell, Column, ColumnKind, Columns, Condition, Conditions, DatasetError, Date, HeldTable, Role, Unit, Values};
use eventfull_table_api::{BlockOwned, CellsOwned, ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned, Stored, ValuesOwned};

/// The columns that `sent` describes.
///
/// # Errors
///
/// What [Columns::new] refuses, or a kind this version does not know.
pub fn columns(sent: &[ColumnOwned]) -> Result<Columns, DatasetError> {
    let column = |column: &ColumnOwned| {
        let kind = match &column.kind {
            KindOwned::Number { stored } => ColumnKind::Number { stored: element(*stored).ok_or_else(newer)? },
            KindOwned::Date => ColumnKind::Date,
            KindOwned::Text => ColumnKind::Text,
            KindOwned::Choice { choices } => ColumnKind::Choice(choices.iter().map(|text| Arc::from(text.as_str())).collect()),
            KindOwned::Unknown(_) => return Err(newer()),
        };
        let role = match column.role {
            eventfull_table_api::Role::Independent => Role::Independent,
            eventfull_table_api::Role::Measured => Role::Measured,
            eventfull_table_api::Role::Label => Role::Label,
            eventfull_table_api::Role::ErrorOf(of) => {
                let of = sent.get(usize::from(of));
                let of = of.ok_or_else(|| DatasetError::Damaged("an error of a column that is not there".into()))?;
                Role::ErrorOf(of.name.clone())
            }
            eventfull_table_api::Role::Unknown(_) => return Err(newer()),
        };
        Ok(Column {
            name: column.name.clone(),
            kind,
            unit: Unit::from(column.unit.as_str()),
            role,
        })
    };
    Columns::new(sent.iter().map(column).collect::<Result<_, _>>()?)
}

const fn element(stored: Stored) -> Option<Element> {
    Some(match stored {
        Stored::I8 => Element::I8,
        Stored::U8 => Element::U8,
        Stored::I16 => Element::I16,
        Stored::U16 => Element::U16,
        Stored::I32 => Element::I32,
        Stored::U32 => Element::U32,
        Stored::I64 => Element::I64,
        Stored::U64 => Element::U64,
        Stored::F32 => Element::F32,
        Stored::F64 => Element::F64,
        Stored::Unknown(_) => return None,
    })
}

fn newer() -> DatasetError {
    DatasetError::Damaged("a column is of a kind this version does not know".into())
}

/// The conditions that `sent` names.
///
/// # Errors
///
/// What [Conditions::new] refuses, or a kind this version does not know.
pub fn conditions(sent: &[ConditionOwned]) -> Result<Conditions, DatasetError> {
    let condition = |condition: &ConditionOwned| match &condition.value {
        ConditionValueOwned::Number { value, unit } => Ok(Condition::number(&condition.name, *value, unit)),
        ConditionValueOwned::Text(text) => Ok(Condition::text(&condition.name, text)),
        ConditionValueOwned::Unknown(_) => Err(newer()),
    };
    Conditions::new(sent.iter().map(condition).collect::<Result<_, _>>()?)
}

/// The cells `sent` for `column`. An integer beyond 2^53 is rounded to the nearest number, as every read of a table does.
///
/// # Errors
///
/// They are not of the column.
pub fn values(sent: &CellsOwned, column: &Column) -> Result<Values, DatasetError> {
    macro_rules! numbers {
        ($values:expr, $of:expr) => {{
            let of = $of;
            Values::Numbers(
                $values
                    .iter()
                    .enumerate()
                    .map(|(at, value)| if is_missing(sent, at) { f64::NAN } else { of(*value) })
                    .collect(),
            )
        }};
    }
    let values = match &sent.values {
        ValuesOwned::I8(v) => numbers!(v, f64::from),
        ValuesOwned::U8(v) => numbers!(v, f64::from),
        ValuesOwned::I16(v) => numbers!(v, f64::from),
        ValuesOwned::U16(v) => numbers!(v, f64::from),
        ValuesOwned::I32(v) => numbers!(v, f64::from),
        ValuesOwned::U32(v) => numbers!(v, f64::from),
        ValuesOwned::I64(v) => numbers!(v, |value: i64| value as f64),
        ValuesOwned::U64(v) => numbers!(v, |value: u64| value as f64),
        ValuesOwned::F32(v) => numbers!(v, f64::from),
        ValuesOwned::F64(v) => Values::Numbers(v.clone()),
        ValuesOwned::Dates(v) => {
            let date = |(at, value): (usize, &i64)| (!is_missing(sent, at)).then(|| Date::from_raw(*value));
            Values::Dates(v.iter().enumerate().map(date).collect())
        }
        ValuesOwned::Texts { ends, .. } => Values::Texts((0..ends.len()).map(|at| sent.text(at).map(Arc::from)).collect()),
        ValuesOwned::Choices(places) => {
            let ColumnKind::Choice(choices) = &column.kind else {
                return Err(unfit(column));
            };
            let text = |(at, place): (usize, &u16)| {
                if is_missing(sent, at) {
                    return Ok(None);
                }
                choices.get(usize::from(*place)).cloned().map(Some).ok_or_else(|| unfit(column))
            };
            Values::Texts(places.iter().enumerate().map(text).collect::<Result<_, _>>()?)
        }
        ValuesOwned::Unknown(_) => return Err(newer()),
    };
    if values.fit(&column.kind) { Ok(values) } else { Err(unfit(column)) }
}

fn is_missing(sent: &CellsOwned, at: usize) -> bool {
    sent.missing.get(at).copied().unwrap_or(false)
}

fn unfit(column: &Column) -> DatasetError {
    DatasetError::Kind {
        column: column.name.clone(),
        holds: column.kind.holds(),
        asked: "other cells",
    }
}

/// A table in memory made of the blocks that come.
#[derive(Debug, Clone)]
pub struct TableBuilder {
    columns: Columns,
    conditions: Conditions,
    cells: Vec<Values>,
}

impl TableBuilder {
    /// A table without rows.
    pub fn new(columns: Columns, conditions: Conditions) -> Self {
        let cells = columns.iter().map(|column| Values::of(&column.kind)).collect();
        Self { columns, conditions, cells }
    }

    /// Takes the rows of `block`, a block of this table.
    ///
    /// # Errors
    ///
    /// Its cells are not of the columns. The rows are then taken in part: the table is no result.
    pub fn add(&mut self, block: &BlockOwned) -> Result<(), DatasetError> {
        if block.columns.len() != self.columns.len() {
            return Err(DatasetError::Damaged("a block has not as many columns as its table".into()));
        }
        for ((column, cells), sent) in self.columns.iter().zip(&mut self.cells).zip(&block.columns) {
            let more = values(sent, column)?;
            for cell in (0..more.len()).map(|at| more.get(at).unwrap_or(Cell::Missing)) {
                if !cells.push(cell) {
                    return Err(unfit(column));
                }
            }
        }
        Ok(())
    }

    /// The table with the rows that came.
    ///
    /// # Errors
    ///
    /// What [HeldTable::new] refuses.
    pub fn finish(self) -> Result<HeldTable, DatasetError> {
        HeldTable::new(self.columns, self.conditions, self.cells)
    }
}
