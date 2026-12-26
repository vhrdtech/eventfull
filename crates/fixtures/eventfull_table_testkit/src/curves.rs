//! Curves made for the needs of a step.

use eventfull_step_api::{InputColumnOwned, InputInfoOwned, InputOwned, KindNeeded, NeedOwned, RoleNeeded};
use eventfull_table_api::{CellsOwned, ColumnOwned, KindOwned, Role, Stored, ValuesOwned};

/// The rows of a plain table.
const ROWS: usize = 240;

/// A table for an input, with its rows.
#[derive(Debug, Clone)]
pub struct Table {
    /// What a request says of it.
    pub input: InputOwned,
    /// Its columns.
    pub cells: Vec<CellsOwned>,
}

/// What is unlike a plain table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Twist {
    /// Nothing.
    Plain,
    /// No row.
    Empty,
    /// A single row.
    One,
    /// Two rows.
    Two,
    /// Every seventh cell is missing.
    Holes,
    /// No cell has a value.
    AllMissing,
    /// Every number is the same.
    Flat,
    /// The axis across falls.
    Falling,
    /// Each place of the axis is there twice.
    Doubled,
    /// Numbers near the largest there are.
    Huge,
    /// Some numbers are infinite.
    Infinite,
}

impl Twist {
    /// All that are awkward.
    pub const AWKWARD: [Self; 10] = [
        Self::Empty,
        Self::One,
        Self::Two,
        Self::Holes,
        Self::AllMissing,
        Self::Flat,
        Self::Falling,
        Self::Doubled,
        Self::Huge,
        Self::Infinite,
    ];

    const fn rows(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One => 1,
            Self::Two => 2,
            _ => ROWS,
        }
    }

    /// Whether the cell in `row` of the column at `column` is missing.
    const fn is_missing(self, column: usize, row: usize) -> bool {
        match self {
            Self::Holes => (row + column) % 7 == 3,
            Self::AllMissing => true,
            _ => false,
        }
    }
}

/// The tables for the inputs of a step: as few as it needs, or as many as it takes up to two each.
pub fn tables(inputs: &[InputInfoOwned], twist: Twist, most: bool) -> Vec<Table> {
    let mut tables = Vec::new();
    for (info, input) in inputs.iter().zip(0_u16..) {
        let count = if most {
            info.tables_max.min(2).max(info.tables_min)
        } else {
            info.tables_min
        };
        // a step without a table has nothing to work on: the first input gets one where it may
        let count = if input == 0 { count.max(info.tables_max.min(1)) } else { count };
        tables.extend((0..count).map(|n| table(info, input, n, twist, most)));
    }
    tables
}

fn table(info: &InputInfoOwned, input: u16, n: u16, twist: Twist, most: bool) -> Table {
    let mut columns = Vec::new();
    let mut cells = Vec::new();
    for (need, at) in info.needs.iter().zip(0_u16..) {
        let count = if most {
            need.columns_max.min(2).max(need.columns_min)
        } else {
            need.columns_min
        };
        for more in 0..count {
            let column = columns.len();
            columns.push(InputColumnOwned { need: at, column: described(need, at, more) });
            cells.push(made(need, column + usize::from(n), twist));
        }
    }
    let input = InputOwned {
        input,
        name: format!("Sample {input}.{n}"),
        columns,
        conditions: Vec::new(),
        rows: twist.rows() as u64,
    };
    Table { input, cells }
}

fn described(need: &NeedOwned, at: u16, more: u16) -> ColumnOwned {
    ColumnOwned {
        name: format!("column {at}.{more}"),
        unit: if need.role == RoleNeeded::Independent {
            "1/cm".to_owned()
        } else {
            String::new()
        },
        role: match need.role {
            RoleNeeded::Independent => Role::Independent,
            RoleNeeded::Label => Role::Label,
            _ => Role::Measured,
        },
        kind: match need.kind {
            KindNeeded::Date => KindOwned::Date,
            KindNeeded::Text => KindOwned::Text,
            _ => KindOwned::Number { stored: Stored::F64 },
        },
    }
}

fn made(need: &NeedOwned, column: usize, twist: Twist) -> CellsOwned {
    let rows = 0..twist.rows();
    let missing = || {
        let missing: Vec<bool> = rows.clone().map(|row| twist.is_missing(column, row)).collect();
        if missing.contains(&true) { missing } else { Vec::new() }
    };
    match need.kind {
        KindNeeded::Text => {
            let texts: Vec<_> = rows.map(|row| (!twist.is_missing(column, row)).then(|| format!("Prüfling {}", row % 9))).collect();
            CellsOwned::texts(texts.iter().map(Option::as_deref)).expect("a few short texts")
        }
        KindNeeded::Date => {
            let date = |(row, minute)| {
                if twist.is_missing(column, row) {
                    0
                } else {
                    1_700_000_000_000_000_000 + minute * 60_000_000_000
                }
            };
            CellsOwned {
                missing: missing(),
                values: ValuesOwned::Dates(rows.zip(0_i64..).map(date).collect()),
            }
        }
        _ => {
            let is_axis = need.role == RoleNeeded::Independent;
            let number = |row| {
                if twist.is_missing(column, row) {
                    f64::NAN
                } else {
                    number(is_axis, column, row, twist)
                }
            };
            CellsOwned::numbers(rows.map(number).collect())
        }
    }
}

/// Two bands on a slope with a little noise, or the axis below them. Only sums, products and quotients, so that every PC
/// makes the same bits.
fn number(is_axis: bool, column: usize, row: usize, twist: Twist) -> f64 {
    let x = row as f64;
    if is_axis {
        return match twist {
            Twist::Falling => 3000.0 - 5.0 * x,
            Twist::Doubled => 1000.0 + 5.0 * (row / 2) as f64,
            Twist::Flat => 1000.0,
            _ => 1000.0 + 5.0 * x,
        };
    }
    let band = |at: f64, width: f64, height: f64| height / (1.0 + (x - at) * (x - at) / (width * width));
    let noise = ((row * 7919 + column * 104_729) % 101) as f64 / 101.0;
    let counts = 100.0 + 0.2 * x + band(70.0, 6.0, 900.0) + band(150.0, 9.0, 600.0) + 4.0 * noise;
    match twist {
        Twist::Flat => 7.0,
        Twist::Huge => counts * 1e305,
        Twist::Infinite if row % 50 == 20 => f64::INFINITY,
        Twist::Infinite if row % 50 == 40 => f64::NEG_INFINITY,
        _ => counts,
    }
}
