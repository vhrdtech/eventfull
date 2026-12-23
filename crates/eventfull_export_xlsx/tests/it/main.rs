//! Workbooks read back by another implementation, and exports that end early.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden sheet from what the export gives.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use core::ops::ControlFlow;
use std::fmt::Write as _;
use std::io::{Cursor, Read as _, Seek, SeekFrom, Write};
use std::path::Path;

use calamine::{Data, Reader as _, Xlsx as Book};
use eventfull_export_base::{
    Column, ExportError, Fact, Format as _, Head, Kind, LossKind, Options, Progress, Rows, Source, SourceError, TimeBase, TimeForm, Units,
    Value, export, export_to,
};
use eventfull_export_xlsx::{SHEET_ROWS_MAX, Xlsx};
use eventfull_time::Tick;
use exact_units::Ratio64;

struct Table<I> {
    head: Head,
    rows: I,
}

impl<I: Iterator<Item = Vec<Value>> + Send> Source for Table<I> {
    fn head(&self) -> &Head {
        &self.head
    }

    fn next(&mut self, rows: &mut Rows) -> Result<(), SourceError> {
        while rows.room() > 0 {
            let Some(row) = self.rows.next() else { break };
            rows.push(row)?;
        }
        Ok(())
    }
}

fn column(name: &str, unit: &str, kind: Kind) -> Column {
    Column {
        name: name.to_owned(),
        unit: unit.to_owned(),
        description: format!("The {name}."),
        kind,
    }
}

/// A table of `columns` whose every value stands in one row.
fn one_row(title: &str, columns: Vec<(Kind, Value)>) -> Table<impl Iterator<Item = Vec<Value>> + Send> {
    let (kinds, values): (Vec<_>, Vec<_>) = columns.into_iter().unzip();
    let columns = kinds.into_iter().enumerate().map(|(n, kind)| column(&format!("C{n}"), "V", kind)).collect();
    let time = TimeBase {
        rate: Ratio64::int(1_000_000).unwrap(),
        start: Tick(500_000),
        wall_zero: Some(1_763_200_000_000_000_000),
    };
    let facts = vec![
        Fact {
            name: "Rate".to_owned(),
            value: Value::Ratio { num: 48_000, den: 1 },
            unit: "Hz".to_owned(),
        },
        Fact {
            name: "Window".to_owned(),
            value: Value::Text("Hann <1>".to_owned()),
            unit: String::new(),
        },
    ];
    let head = Head::new(title, columns).unwrap().with_time(time).with_facts(facts).unwrap();
    Table { head, rows: vec![values].into_iter() }
}

fn on(_: Progress) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

fn written(source: &mut dyn Source, options: Options) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    export_to(source, &Xlsx, options, &mut out, &on).unwrap();
    out.into_inner()
}

fn opened(bytes: Vec<u8>) -> Book<Cursor<Vec<u8>>> {
    Book::new(Cursor::new(bytes)).unwrap()
}

/// The cells of row `row` of the first sheet; what is no cell is empty.
fn row_of(bytes: Vec<u8>, row: usize, columns: usize) -> Vec<Data> {
    let mut book = opened(bytes);
    let sheet = book.worksheet_range_at(0).unwrap().unwrap();
    let row = u32::try_from(row).unwrap();
    (0..columns)
        .map(|n| sheet.get_value((row, u32::try_from(n).unwrap())).cloned().unwrap_or(Data::Empty))
        .collect()
}

fn text(text: &str) -> Data {
    Data::String(text.to_owned())
}

const INT: Kind = Kind::Int { min: 0, max: 1 };

#[test]
fn numbers_are_numbers_and_what_would_be_rounded_is_text() {
    let decimal = |mantissa, exponent| (Kind::Decimal { digits_max: 30 }, Value::Decimal { mantissa, exponent });
    let ratio = |num, den| (Kind::Ratio { den }, Value::Ratio { num, den });
    let cells = [
        ((INT, Value::Int(-999_999_999_999_999)), Data::Float(-999_999_999_999_999.0)),
        ((INT, Value::Int(1_000_000_000_000_000)), text("1000000000000000")),
        ((INT, Value::Int(i128::MIN)), text(&i128::MIN.to_string())),
        (decimal(3_300, -3), Data::Float(3.3)),
        (decimal(1_234_567_890_123_456, -6), text("1234567890.123456")),
        (ratio(48_000, 4096), Data::Float(11.71875)),
        (ratio(44_100, 8_388_608), Data::Float(44_100.0 / 8_388_608.0)),
        (ratio(1, 3), Data::Float(1.0 / 3.0)),
        (ratio(1, 0), text("n/a")),
        ((Kind::F32, Value::F32(-60.1)), Data::Float(-60.1)),
        ((Kind::F64, Value::F64(core::f64::consts::PI)), Data::Float(core::f64::consts::PI)),
        ((Kind::F64, Value::F64(1e-300)), Data::Float(1e-300)),
        ((Kind::F64, Value::F64(5e-324)), text("5e-324")),
        ((Kind::F64, Value::F64(f64::NAN)), text("NaN")),
        ((Kind::F64, Value::F64(f64::NEG_INFINITY)), text("-inf")),
        ((Kind::Bool, Value::Bool(true)), Data::Bool(true)),
        ((INT, Value::NotRecorded), text("n/a")),
        ((INT, Value::Empty), Data::Empty),
        ((INT, Value::Text("=1+1 <&> \"é\" \n end ".to_owned())), text("=1+1 <&> \"é\" \n end ")),
        ((INT, Value::Bytes(vec![0, 255])), text("00ff")),
        ((Kind::Time, Value::Time(Tick(1_750_001))), Data::Float(1.250_001)),
    ];
    let (given, want): (Vec<_>, Vec<_>) = cells.into_iter().unzip();
    let columns = given.len();
    let got = row_of(written(&mut one_row("Values", given), Options::default()), 1, columns);
    for (n, (got, want)) in got.iter().zip(&want).enumerate() {
        assert_eq!(got, want, "column {n}");
    }
}

#[test]
fn the_facts_have_a_sheet_of_their_own() {
    let mut table = one_row("Bench: run/1", vec![(INT, Value::Int(7)), (Kind::Time, Value::Time(Tick(500_000)))]);
    let mut book = opened(written(&mut table, Options::default()));
    assert_eq!(book.sheet_names(), ["Bench  run 1", "Parameters"]);
    let facts = book.worksheet_range("Parameters").unwrap();
    let rows: Vec<Vec<Data>> = facts.rows().map(<[Data]>::to_vec).collect();
    assert_eq!(rows[1], [text("Rate"), Data::Float(48_000.0), text("Hz")]);
    assert_eq!(rows[2], [text("Window"), text("Hann <1>"), Data::Empty]);
    assert_eq!(rows[5], [text("C0"), text("The C0."), text("V")]);
    assert_eq!(rows[6], [text("C1"), text("The C1."), text("s")]);
    let mut bare = one_row("Bench", vec![(INT, Value::Int(7))]);
    let book = opened(written(&mut bare, Options { provenance: false, ..Options::default() }));
    assert_eq!(book.sheet_names(), ["Bench"]);
}

#[test]
fn units_and_times_follow_the_options() {
    let options = Options {
        units: Units::Row,
        time: TimeForm::Absolute,
        ..Options::default()
    };
    let mut table = one_row("T", vec![(INT, Value::Int(7)), (Kind::Time, Value::Time(Tick(250_001)))]);
    assert_eq!(Xlsx.losses(&table.head, &options).last().unwrap().kind, LossKind::DateAsText);
    let bytes = written(&mut table, options);
    assert_eq!(row_of(bytes.clone(), 0, 2), [text("C0"), text("C1")]);
    assert_eq!(row_of(bytes.clone(), 1, 2), [text("V"), text("UTC")]);
    assert_eq!(row_of(bytes, 2, 2), [Data::Float(7.0), text("2025-11-15T09:46:40.250001Z")]);
}

/// The part `name` of the workbook `bytes`.
fn part(bytes: &[u8], name: &str) -> String {
    let mut text = String::new();
    zip::ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

#[test]
fn a_small_workbook_is_the_golden_one() {
    let table = || one_row("Golden", vec![(INT, Value::Int(7)), (Kind::F64, Value::F64(0.5)), (INT, Value::NotRecorded)]);
    let options = Options { decimals: Some(2), ..Options::default() };
    let bytes = written(&mut table(), options);
    assert_eq!(bytes, written(&mut table(), options), "equal tables give equal files");
    let names = [
        "[Content_Types].xml",
        "xl/workbook.xml",
        "xl/styles.xml",
        "xl/worksheets/sheet1.xml",
        "xl/worksheets/sheet2.xml",
    ];
    let mut got = String::new();
    for name in names {
        writeln!(
            got,
            "== {name}
{}",
            part(&bytes, name).replace(
                "><", ">
<"
            )
        )
        .unwrap();
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/small.txt");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    assert_eq!(got, std::fs::read_to_string(&path).unwrap());
}

#[test]
fn a_long_table_goes_on_in_the_next_sheet() {
    let rows = u64::from(SHEET_ROWS_MAX) + 9;
    let head = Head::new("Long", vec![column("N", "", Kind::Int { min: 0, max: i128::from(rows) })]).unwrap();
    let mut table = Table { head, rows: (0..rows).map(|n| vec![Value::Int(i128::from(n))]) };
    let bytes = written(&mut table, Options::default());
    let mut book = opened(bytes);
    assert_eq!(book.sheet_names(), ["Long", "Long 2", "Parameters"]);
    let second = book.worksheet_range("Long 2").unwrap();
    assert_eq!(second.get_value((0, 0)), Some(&text("N")), "the names stand over every sheet");
    let first = Data::Float(f64::from(SHEET_ROWS_MAX - 1));
    assert_eq!(second.get_value((1, 0)), Some(&first));
    assert_eq!(second.height(), 11);
}

#[test]
fn a_stopped_workbook_leaves_no_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.xlsx");
    for stop_at in [0, 1024, 3000] {
        let head = Head::new("N", vec![column("N", "", INT)]).unwrap();
        let mut table = Table { head, rows: (0..3000).map(|n| vec![Value::Int(n)]) };
        let stop = |p: Progress| {
            if p.rows >= stop_at {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let ended = export(&mut table, &Xlsx, Options::default(), &path, &stop);
        assert!(matches!(ended, Err(ExportError::Stopped)), "{ended:?}");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0, "stopped at row {stop_at}");
    }
}

/// An output with room for so many bytes.
struct Full(usize);

impl Write for Full {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or(std::io::ErrorKind::StorageFull)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Full {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

#[test]
fn a_full_disk_is_told_wherever_it_happens() {
    for room in [0, 100, 700, 1500] {
        let mut table = one_row("Full", vec![(INT, Value::Int(7))]);
        let error = export_to(&mut table, &Xlsx, Options::default(), Full(room), &on).unwrap_err();
        let ExportError::Write(cause) = &error else {
            panic!("{room}: {error:?}")
        };
        assert_eq!(cause.kind(), std::io::ErrorKind::StorageFull);
    }
}
