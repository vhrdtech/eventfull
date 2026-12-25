//! What the columns of a table are.

use std::sync::Arc;

use eventfull_core::{ClockKey, Element};

use crate::{ColumnIndex, DatasetError, Unit};

/// The most bytes a name of a column, a condition or an axis holds, and a unit's symbol.
pub const NAME_BYTES_MAX: usize = 255;

/// The most columns a table has.
pub const COLUMNS_MAX: usize = 4096;

/// What the cells of a column are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColumnKind {
    /// Numbers in the column's unit. They read as `f64` whatever they are stored as; a stored integer beyond 2^53 is
    /// rounded to the nearest.
    Number {
        /// What they are stored as, for a writer, and for an export that keeps the type: `I16`. One real number:
        /// [Columns::new] refuses a pair and a bit.
        stored: Element,
    },
    /// Moments of the calendar in UTC, exact to a nanosecond: the day a board was tested.
    Date,
    /// Moments of a recording: ticks of this clock. A row of such a table can move a timeline's cursor.
    Time(ClockKey),
    /// Texts, each its own: a remark, a serial number.
    Text,
    /// Texts out of a fixed list, in its order: `pass`, `fail`. They read as texts.
    Choice(Arc<[Arc<str>]>),
}

impl ColumnKind {
    /// What such a column holds, for a message: `numbers`, `dates`, `times`, `text`, `choices`.
    pub fn holds(&self) -> &'static str {
        match self {
            Self::Number { .. } => "numbers",
            Self::Date => "dates",
            Self::Time(_) => "times",
            Self::Text => "text",
            Self::Choice(_) => "choices",
        }
    }
}

/// What a column is for. It picks a table's first plot, and the column two tables are compared along.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Role {
    /// Set by whoever measured, the others follow it: the load current of a sweep, the frequency of a response.
    Independent,
    /// Measured, or computed from what was.
    #[default]
    Measured,
    /// How far the column of this name may be off, plus and minus, in its unit or a relative of it.
    ErrorOf(String),
    /// Names a row: `B3`.
    Label,
}

/// One column of a table.
///
/// ```
/// use eventfull_dataset::{Column, Role};
///
/// let current = Column::number("load current", "A").role(Role::Independent);
/// assert_eq!(current.title(), "load current (A)");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Its name, unlike every other column's: `load current`.
    pub name: String,
    /// What its cells are.
    pub kind: ColumnKind,
    /// The unit of its numbers; none for every other kind.
    pub unit: Unit,
    /// What it is for.
    pub role: Role,
}

impl Column {
    /// A column of `kind` without a unit, measured.
    pub fn new(name: &str, kind: ColumnKind) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            unit: Unit::none(),
            role: Role::default(),
        }
    }

    /// A column of numbers in `unit`, stored as `f64`, measured; `""` for no unit.
    pub fn number(name: &str, unit: &str) -> Self {
        Self {
            unit: Unit::from(unit),
            ..Self::new(name, ColumnKind::Number { stored: Element::F64 })
        }
    }

    /// A column of texts that names its rows.
    pub fn label(name: &str) -> Self {
        Self::new(name, ColumnKind::Text).role(Role::Label)
    }

    /// The same column with another role.
    #[must_use]
    pub fn role(self, role: Role) -> Self {
        Self { role, ..self }
    }

    /// Whether its cells are numbers.
    pub fn is_number(&self) -> bool {
        matches!(self.kind, ColumnKind::Number { .. })
    }

    /// Its name and unit, as a head or an axis writes them: `load current (A)`, `coherence`.
    pub fn title(&self) -> String {
        if self.unit.is_none() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.unit)
        }
    }
}

/// The columns of a table in order, checked against each other.
///
/// ```
/// use eventfull_dataset::{Column, Columns, DatasetError};
///
/// let columns = Columns::new(vec![Column::label("board"), Column::number("ripple", "mV")]).unwrap();
/// let ripple = columns.find("ripple").unwrap();
/// assert_eq!(columns.get(ripple).unwrap().title(), "ripple (mV)");
/// assert_eq!(columns.find("loss"), Err(DatasetError::NoColumn("loss".into())));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Columns(Arc<[Column]>);

impl Columns {
    /// The columns of a table, from the left; none at all is a table nobody described yet.
    ///
    /// Refused: more than [COLUMNS_MAX]; a name that is empty, longer than [NAME_BYTES_MAX], holds a control character
    /// or is there twice; a unit on a column that holds no numbers; numbers stored as a pair or a bit; an error of a
    /// column that is not here, holds no numbers, or has a unit that does not go with it.
    pub fn new(columns: Vec<Column>) -> Result<Self, DatasetError> {
        if columns.len() > COLUMNS_MAX {
            return Err(DatasetError::TooWide { has: columns.len(), max: COLUMNS_MAX });
        }
        let mut names = std::collections::BTreeSet::new();
        for column in &columns {
            check_name(&column.name)?;
            if !column.unit.is_none() {
                check_name(column.unit.symbol())?;
            }
            if !names.insert(column.name.as_str()) {
                return Err(DatasetError::Twice(column.name.clone()));
            }
            check_kind(column)?;
        }
        let all = Self(columns.into());
        for column in &all {
            all.check_error_of(column)?;
        }
        Ok(all)
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The column at `at`.
    pub fn get(&self, at: ColumnIndex) -> Result<&Column, DatasetError> {
        self.0.get(at.get() as usize).ok_or(DatasetError::NoColumnAt(at))
    }

    /// The columns from the left.
    pub fn iter(&self) -> std::slice::Iter<'_, Column> {
        self.0.iter()
    }

    /// The places of the columns from the left: what [TableSource::rows](crate::TableSource::rows) takes for all.
    pub fn places(&self) -> Vec<ColumnIndex> {
        (0..self.0.len() as u32).map(ColumnIndex::new).collect()
    }

    /// Where the column named `name` is, by the exact name.
    pub fn find(&self, name: &str) -> Result<ColumnIndex, DatasetError> {
        let at = self.0.iter().position(|c| c.name == name);
        at.map(|at| ColumnIndex::new(at as u32)).ok_or_else(|| DatasetError::NoColumn(name.to_owned()))
    }

    /// Where the column of numbers named `name` is; a column of another kind is an error that says so.
    pub fn find_number(&self, name: &str) -> Result<ColumnIndex, DatasetError> {
        let at = self.find(name)?;
        let column = self.get(at)?;
        if column.is_number() {
            Ok(at)
        } else {
            Err(DatasetError::Kind {
                column: name.to_owned(),
                holds: column.kind.holds(),
                asked: "numbers",
            })
        }
    }

    /// The column that says how far the one named `name` may be off, if there is one: the first of them.
    pub fn error_of(&self, name: &str) -> Option<ColumnIndex> {
        let at = self.0.iter().position(|c| matches!(&c.role, Role::ErrorOf(of) if of == name))?;
        Some(ColumnIndex::new(at as u32))
    }

    /// The first column of numbers that was set ([Role::Independent]): what a plot goes along.
    pub fn independent(&self) -> Option<ColumnIndex> {
        let at = self.0.iter().position(|c| c.role == Role::Independent && c.is_number())?;
        Some(ColumnIndex::new(at as u32))
    }

    /// Refuses an error of a column it can't be of.
    fn check_error_of(&self, column: &Column) -> Result<(), DatasetError> {
        let Role::ErrorOf(of) = &column.role else {
            return Ok(());
        };
        let of = self.get(self.find_number(of)?)?;
        if !column.is_number() {
            return Err(DatasetError::Kind {
                column: column.name.clone(),
                holds: column.kind.holds(),
                asked: "numbers",
            });
        }
        if column.unit.factor_to(&of.unit).is_none() {
            let text = column.unit.symbol().to_owned();
            return Err(DatasetError::Text { text, why: "an error is in the unit of its column" });
        }
        Ok(())
    }
}

impl<'a> IntoIterator for &'a Columns {
    type Item = &'a Column;
    type IntoIter = std::slice::Iter<'a, Column>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Refuses a unit without numbers, and numbers that are not one real number each.
fn check_kind(column: &Column) -> Result<(), DatasetError> {
    match column.kind {
        ColumnKind::Number {
            stored: Element::ComplexI16 | Element::ComplexF32 | Element::Bool,
        } => Err(DatasetError::Kind {
            column: column.name.clone(),
            holds: "pairs or bits",
            asked: "numbers",
        }),
        ColumnKind::Number { .. } => Ok(()),
        _ if column.unit.is_none() => Ok(()),
        _ => Err(DatasetError::Text {
            text: column.unit.symbol().to_owned(),
            why: "only numbers have a unit",
        }),
    }
}

/// Refuses a text that can't name a column, a condition or an axis.
pub(crate) fn check_name(text: &str) -> Result<(), DatasetError> {
    let why = if text.trim().is_empty() {
        "it is empty"
    } else if text.len() > NAME_BYTES_MAX {
        "it is longer than 255 bytes"
    } else if text.chars().any(char::is_control) {
        "it holds a control character"
    } else {
        return Ok(());
    };
    let end = text.floor_char_boundary(NAME_BYTES_MAX);
    Err(DatasetError::Text { text: text.get(..end).unwrap_or_default().to_owned(), why })
}
