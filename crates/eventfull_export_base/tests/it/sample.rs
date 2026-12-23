//! A table with a column of every kind, and exports of it to memory.

use core::ops::ControlFlow;
use std::io::Cursor;

use eventfull_export_base::{Column, Fact, Format, Head, Kind, Options, Progress, Rows, Source, SourceError, TimeBase, Value, export_to};
use eventfull_time::Tick;
use exact_units::Ratio64;

/// A source of rows held in memory, given in pieces of `piece`.
pub(crate) struct Table {
    pub(crate) head: Head,
    pub(crate) rows: std::vec::IntoIter<Vec<Value>>,
    pub(crate) piece: usize,
}

impl Table {
    pub(crate) fn new(head: Head, rows: Vec<Vec<Value>>) -> Self {
        Self {
            head: head.with_rows(rows.len() as u64),
            rows: rows.into_iter(),
            piece: 2,
        }
    }
}

impl Source for Table {
    fn head(&self) -> &Head {
        &self.head
    }

    fn next(&mut self, rows: &mut Rows) -> Result<(), SourceError> {
        for row in self.rows.by_ref().take(self.piece) {
            rows.push(row)?;
        }
        Ok(())
    }
}

pub(crate) fn column(name: &str, unit: &str, kind: Kind) -> Column {
    Column {
        name: name.to_owned(),
        unit: unit.to_owned(),
        description: format!("The {name}."),
        kind,
    }
}

/// A pace that never stops.
pub(crate) fn on(_: Progress) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

/// A column of every kind, each with a plain value, an awkward one, one not recorded and an empty cell.
pub(crate) fn every_kind() -> Table {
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
    let facts = vec![
        fact("Project", Value::Text("Bench\nrun".to_owned()), ""),
        fact("Rate", Value::Ratio { num: 48_000, den: 1 }, "Hz"),
        fact("Averaged", Value::Bool(true), ""),
        fact("Date", Value::NotRecorded, ""),
        fact("Span from", Value::Time(Tick(1_500_000)), ""),
    ];
    let time = TimeBase {
        rate: Ratio64::int(1_000_000).unwrap(),
        start: Tick(1_000_000),
        wall_zero: Some(1_763_200_000_000_000_000),
    };
    let head = Head::new("Every kind", columns).unwrap().with_facts(facts).unwrap().with_time(time);
    let rows = vec![
        vec![
            Value::Time(Tick(1_000_000)),
            Value::Int(1),
            Value::Decimal { mantissa: 3300, exponent: -3 },
            Value::Ratio { num: 48_000, den: 4096 },
            Value::F32(-60.1),
            Value::F64(0.1),
            Value::Bool(true),
            Value::Text("plain".to_owned()),
            Value::Bytes(vec![0x0a, 0xff]),
        ],
        vec![
            Value::Time(Tick(1_250_001)),
            Value::Int(i128::from(u64::MAX)),
            Value::Decimal { mantissa: -12_345_678_901_234_567_890, exponent: -6 },
            Value::Ratio { num: 1, den: 3 },
            Value::F32(f32::NEG_INFINITY),
            Value::F64(5e-324),
            Value::Bool(false),
            Value::Text("=SUM(A1;\"B, C\")\nnext".to_owned()),
            Value::Bytes(Vec::new()),
        ],
        core::iter::once(Value::Time(Tick(2_000_000)))
            .chain(core::iter::repeat_n(Value::NotRecorded, 8))
            .collect(),
        vec![
            Value::Empty,
            Value::Empty,
            Value::Empty,
            Value::Empty,
            Value::F32(f32::NAN),
            Value::F64(-0.0),
            Value::Empty,
            Value::Text("n/a".to_owned()),
            Value::Empty,
        ],
        core::iter::repeat_n(Value::Empty, 7).chain([Value::Text(String::new()), Value::Empty]).collect(),
    ];
    Table::new(head, rows)
}

fn fact(name: &str, value: Value, unit: &str) -> Fact {
    Fact { name: name.to_owned(), value, unit: unit.to_owned() }
}

/// `source` as `format` in memory, as text.
pub(crate) fn text(source: &mut dyn Source, format: &dyn Format, options: Options) -> String {
    let mut out = Cursor::new(Vec::new());
    export_to(source, format, options, &mut out, &on).unwrap();
    String::from_utf8(out.into_inner()).unwrap()
}
