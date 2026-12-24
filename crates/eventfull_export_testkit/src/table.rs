//! A table with a column of every kind.

use eventfull_export_host::{Cell, Rows, Source, SourceError};
use eventfull_export_module::api::{Clock, ColumnOwned, DataOwned, FactOwned, Kind, Ratio, Role, ScalarOwned, ShapeOwned, TrackOwned};

/// A source of rows held in memory, given in pieces of `piece`.
pub struct Table<'a> {
    /// What it is.
    pub track: TrackOwned,
    /// The rows not given yet.
    pub rows: std::vec::IntoIter<Vec<Cell<'a>>>,
    /// Rows a piece.
    pub piece: usize,
}

impl<'a> Table<'a> {
    /// `rows` under `columns`, two a piece, on [clock] and without facts.
    pub fn new(columns: Vec<ColumnOwned>, rows: Vec<Vec<Cell<'a>>>) -> Self {
        let shape = ShapeOwned::Table { columns, rows: Some(rows.len() as u64) };
        let track = TrackOwned {
            name: "Table".to_owned(),
            source: String::new(),
            clock: clock(),
            facts: Vec::new(),
            shape,
        };
        Self { track, rows: rows.into_iter(), piece: 2 }
    }
}

impl Source for Table<'_> {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        let ShapeOwned::Table { columns, .. } = &self.track.shape else {
            return Err("the track is no table".into());
        };
        let mut rows = Rows::new(columns);
        for row in self.rows.by_ref().take(self.piece) {
            rows.push(&row)?;
        }
        Ok(rows.take())
    }
}

/// Microseconds that start at 1 s, tick 0 on 15 November 2025.
pub const fn clock() -> Clock {
    Clock {
        ticks_per_second: Ratio { num: 1_000_000, den: 1 },
        start: 1_000_000,
        wall_zero: Some(1_763_200_000_000_000_000),
    }
}

/// A column with its unit; its description names it.
pub fn column(name: &str, unit: &str, kind: Kind) -> ColumnOwned {
    ColumnOwned {
        name: name.to_owned(),
        unit: unit.to_owned(),
        description: format!("The {name}."),
        role: if kind == Kind::Time { Role::Start } else { Role::Value },
        kind,
    }
}

/// A column of every kind, each with a plain value, an awkward one, one not recorded and an empty cell.
pub fn every_kind() -> Table<'static> {
    let columns = vec![
        column("Time", "", Kind::Time),
        column("Frame", "", Kind::Int { min: 0, max: i128::from(u64::MAX) }),
        column("Voltage", "V", Kind::Decimal { digits_max: 20 }),
        column("Step", "Hz", Kind::Ratio { den: 3 * 4096 }),
        column("Level", "dBFS", Kind::F32),
        column("Mean", "", Kind::F64),
        column("Ack", "", Kind::Bool),
        column("Note", "", Kind::Text { chars_max: None }),
        column("Data", "", Kind::Bytes { bytes_max: Some(8) }),
    ];
    let rows = vec![
        vec![
            Cell::Time(1_000_000),
            Cell::Int(1),
            Cell::Decimal { mantissa: 3300, exponent: -3 },
            Cell::Ratio { num: 48_000, den: 4096 },
            Cell::F32(-60.1),
            Cell::F64(0.1),
            Cell::Bool(true),
            Cell::Text("plain"),
            Cell::Bytes(&[0x0a, 0xff]),
        ],
        vec![
            Cell::Time(1_250_001),
            Cell::Int(i128::from(u64::MAX)),
            Cell::Decimal { mantissa: -12_345_678_901_234_567_890, exponent: -6 },
            Cell::Ratio { num: 1, den: 3 },
            Cell::F32(f32::NEG_INFINITY),
            Cell::F64(5e-324),
            Cell::Bool(false),
            Cell::Text("=SUM(A1;\"B, C\")\nnext"),
            Cell::Bytes(&[]),
        ],
        core::iter::once(Cell::Time(2_000_000)).chain(core::iter::repeat_n(Cell::NotRecorded, 8)).collect(),
        vec![
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::F32(f32::NAN),
            Cell::F64(-0.0),
            Cell::Empty,
            Cell::Text("n/a"),
            Cell::Empty,
        ],
        core::iter::repeat_n(Cell::Empty, 7).chain([Cell::Text(""), Cell::Empty]).collect(),
    ];
    let mut table = Table::new(columns, rows);
    table.track.facts = vec![
        fact("Project", ScalarOwned::Text("Bench\nrun".to_owned()), ""),
        fact("Rate", ScalarOwned::Ratio { num: 48_000, den: 1 }, "Hz"),
        fact("Averaged", ScalarOwned::Bool(true), ""),
        fact("Date", ScalarOwned::NotRecorded, ""),
        fact("Span from", ScalarOwned::Time(1_500_000), ""),
    ];
    table
}

/// A fact with its unit.
pub fn fact(name: &str, value: ScalarOwned, unit: &str) -> FactOwned {
    FactOwned { name: name.to_owned(), value, unit: unit.to_owned() }
}
