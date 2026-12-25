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
use eventfull_export_host::{Cell, ExportError, Exporter, Order, PIECE_ROWS_MAX, Progress, Rows, Source, SourceError};
use eventfull_export_module::api::{DataOwned, Kind, ScalarOwned, ShapeOwned, TrackOwned};
use eventfull_export_module::settings::{OriginSettings, TimeForm, Units, ValueSettings};
use eventfull_export_module::{Module, losses};
use eventfull_export_testkit::{Recorded, Table, check, column, fact, on, with};
use eventfull_export_xlsx::{SHEET_ROWS_MAX, SHEETS_MAX, Xlsx};
use futures_lite::future::block_on;
use wire_weaver::CallContext;

fn module() -> Module {
    Module::new("tech.vhrd.xlsx", "Excel", "1.0.0", "MIT").format(Xlsx)
}

/// A workbook called `title` with the default settings.
fn order(title: &str) -> Order {
    eventfull_export_testkit::order(&module(), "xlsx", title)
}

/// A table of `columns` whose every value stands in one row.
fn one_row(columns: Vec<(Kind, Cell<'static>)>) -> Table<'static> {
    let (kinds, values): (Vec<_>, Vec<_>) = columns.into_iter().unzip();
    let columns = kinds.into_iter().enumerate().map(|(n, kind)| column(&format!("C{n}"), "V", kind)).collect();
    let mut table = Table::new(columns, vec![values]);
    table.track.clock.start = 500_000;
    table.track.facts = vec![
        fact("Rate", ScalarOwned::Ratio { num: 48_000, den: 1 }, "Hz"),
        fact("Window", ScalarOwned::Text("Hann <1>".to_owned()), ""),
    ];
    table
}

fn written(source: impl Source + 'static, order: &Order) -> Vec<u8> {
    eventfull_export_testkit::written(&module(), order, source)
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

const INT: Kind = Kind::Int { min: i128::MIN, max: i128::MAX };
const TEXT: Kind = Kind::Text { chars_max: None };

#[test]
fn numbers_are_numbers_and_what_would_be_rounded_is_text() {
    let decimal = |mantissa, exponent| (Kind::Decimal { digits_max: 30 }, Cell::Decimal { mantissa, exponent });
    let ratio = |num, den| (Kind::Ratio { den }, Cell::Ratio { num, den });
    let cells = [
        ((INT, Cell::Int(-999_999_999_999_999)), Data::Float(-999_999_999_999_999.0)),
        ((INT, Cell::Int(1_000_000_000_000_000)), text("1000000000000000")),
        ((INT, Cell::Int(i128::MIN)), text(&i128::MIN.to_string())),
        (decimal(3_300, -3), Data::Float(3.3)),
        (decimal(1_234_567_890_123_456, -6), text("1234567890.123456")),
        (ratio(48_000, 4096), Data::Float(11.71875)),
        (ratio(44_100, 8_388_608), Data::Float(44_100.0 / 8_388_608.0)),
        (ratio(1, 3), Data::Float(1.0 / 3.0)),
        ((Kind::F32, Cell::F32(-60.1)), Data::Float(-60.1)),
        ((Kind::F64, Cell::F64(core::f64::consts::PI)), Data::Float(core::f64::consts::PI)),
        ((Kind::F64, Cell::F64(1e-300)), Data::Float(1e-300)),
        ((Kind::F64, Cell::F64(5e-324)), text("5e-324")),
        ((Kind::F64, Cell::F64(f64::NAN)), text("NaN")),
        ((Kind::F64, Cell::F64(f64::NEG_INFINITY)), text("-inf")),
        ((Kind::Bool, Cell::Bool(true)), Data::Bool(true)),
        ((INT, Cell::NotRecorded), text("n/a")),
        ((INT, Cell::Empty), Data::Empty),
        ((TEXT, Cell::Text("=1+1 <&> \"é\" \n end ")), text("=1+1 <&> \"é\" \n end ")),
        ((Kind::Bytes { bytes_max: None }, Cell::Bytes(&[0, 255])), text("00ff")),
        ((Kind::Time, Cell::Time(1_750_001)), Data::Float(1.250_001)),
    ];
    let (given, want): (Vec<_>, Vec<_>) = cells.into_iter().unzip();
    let columns = given.len();
    let got = row_of(written(one_row(given), &order("Values")), 1, columns);
    for (n, (got, want)) in got.iter().zip(&want).enumerate() {
        assert_eq!(got, want, "column {n}");
    }
}

#[test]
fn the_facts_have_a_sheet_of_their_own() {
    let table = one_row(vec![(INT, Cell::Int(7)), (Kind::Time, Cell::Time(500_000))]);
    let mut book = opened(written(table, &order("Bench: run/1")));
    assert_eq!(book.sheet_names(), ["Bench  run 1", "Parameters"]);
    let facts = book.worksheet_range("Parameters").unwrap();
    let rows: Vec<Vec<Data>> = facts.rows().map(<[Data]>::to_vec).collect();
    assert_eq!(rows[1], [text("Rate"), Data::Float(48_000.0), text("Hz")]);
    assert_eq!(rows[2], [text("Window"), text("Hann <1>"), Data::Empty]);
    assert_eq!(rows[5], [text("C0"), text("The C0."), text("V")]);
    assert_eq!(rows[6], [text("C1"), text("The C1."), text("s")]);
    let bare = with(order("Bench"), &OriginSettings { facts: false });
    let book = opened(written(one_row(vec![(INT, Cell::Int(7))]), &bare));
    assert_eq!(book.sheet_names(), ["Bench"]);
}

#[test]
fn units_and_times_follow_the_options() {
    let values = ValueSettings { units: Units::Row, time: TimeForm::Absolute, decimals: None };
    let order = with(order("T"), &values);
    let table = || one_row(vec![(INT, Cell::Int(7)), (Kind::Time, Cell::Time(250_001))]);
    let verdict = check(&module(), &order, table()).unwrap();
    let part = eventfull_export_module::api::Place::Part { track: 0, part: 1 };
    assert_eq!(verdict.losses.last(), Some(&losses::date_as_text(part)));
    let bytes = written(table(), &order);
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
    let table = || one_row(vec![(INT, Cell::Int(7)), (Kind::F64, Cell::F64(0.5)), (INT, Cell::NotRecorded)]);
    let order = with(order("Golden"), &ValueSettings { decimals: Some(2), ..ValueSettings::default() });
    let bytes = written(table(), &order);
    assert_eq!(bytes, written(table(), &order), "equal tables give equal files");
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
    eventfull_export_testkit::golden(path, got.as_bytes());
}

/// So many whole numbers, counted from 0.
struct Count {
    track: TrackOwned,
    next: i128,
    end: i128,
}

impl Source for Count {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        let ShapeOwned::Table { columns, .. } = &self.track.shape else {
            return Err("no table".into());
        };
        let mut rows = Rows::new(columns);
        while self.next < self.end && rows.len() < PIECE_ROWS_MAX {
            rows.push(&[Cell::Int(self.next)])?;
            self.next += 1;
        }
        Ok(rows.take())
    }
}

#[test]
fn a_long_table_goes_on_in_the_next_sheet() {
    let rows = u64::from(SHEET_ROWS_MAX) + 9;
    let mut track = Table::new(vec![column("N", "", Kind::Int { min: 0, max: i128::from(rows) })], vec![]).track;
    if let ShapeOwned::Table { rows: count, .. } = &mut track.shape {
        *count = Some(rows);
    }
    let bytes = written(Count { track, next: 0, end: i128::from(rows) }, &order("Long"));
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
        let mut table = Table::new(vec![column("N", "", INT)], (0..3000).map(|n| vec![Cell::Int(n)]).collect());
        table.piece = 1000;
        let stop = |p: Progress| {
            if p.rows >= stop_at {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let ended = block_on(Exporter::new(&module(), &CallContext::local()).export(
            &order("N"),
            &mut [Box::new(table)],
            core::slice::from_ref(&path),
            &stop,
        ));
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
        let (module, cx) = (module(), CallContext::local());
        let mut sources: [Box<dyn Source>; 1] = [Box::new(one_row(vec![(INT, Cell::Int(7))]))];
        let ended = block_on(Exporter::new(&module, &cx).export_to(&order("Full"), &mut sources, vec![Box::new(Full(room))], &on));
        let error = ended.unwrap_err();
        let ExportError::Write(cause) = &error else {
            panic!("{room}: {error:?}")
        };
        assert_eq!(cause.kind(), std::io::ErrorKind::StorageFull);
    }
}

#[test]
fn the_module_keeps_the_contract() {
    eventfull_export_testkit::check_module(&module());
}

#[test]
fn a_table_of_too_many_rows_is_refused_before_the_start() {
    let of = |rows| {
        let mut table = one_row(vec![(Kind::Bool, Cell::Bool(true))]).track;
        if let ShapeOwned::Table { rows: count, .. } = &mut table.shape {
            *count = Some(rows);
        }
        check(&module(), &order("Long"), Recorded::new(table, vec![]))
    };
    let most = SHEETS_MAX as u64 * u64::from(SHEET_ROWS_MAX - 1);
    assert!(of(most).is_ok());
    let refused = of(most + 1).expect_err("one row too many").to_string();
    assert!(refused.contains("a workbook holds at most"), "{refused}");
}
